// End to end for the browser build: `patina serve` with the trunk bundle,
// driven in headless Chromium through the same doors people and agents
// use. Run from the repository root after `trunk build` in crates/patina-app
// and `cargo build -p patina-app`:
//
//   node e2e/web.mjs [path/to/patina] [path/to/dist]
//
// Screenshots go to e2e-out/web-*.png. Exits non-zero on the first failure.
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createRequire } from "node:module";
import { freePort } from "./port.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const bin = process.argv[2] || "target/debug/patina";
// This checks the classic viewer at /app/: the build without the HTML
// shell (with the shell, /app/ is the shell and the classic viewer is
// /app/classic.html; e2e/shell/ checks those).
const built = resolve(process.argv[3] || "crates/patina-app/dist");
const dist = mkdtempSync(join(tmpdir(), "patina-web-dist-"));
cpSync(built, dist, { recursive: true, filter: (src) => resolve(src) !== join(built, "shell") });
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const data = mkdtempSync(join(tmpdir(), "patina-web-"));
const port = await freePort();
const origin = `http://127.0.0.1:${port}`;

let step = "start";

/// Poll `fn` in the page until it returns something truthy. Unlike
/// page.waitForFunction, this awaits async functions, and it keeps going
/// across a reload.
async function waitFor(page, fn, arg, timeout = 30000) {
  const end = Date.now() + timeout;
  let last;
  while (Date.now() < end) {
    try {
      last = await page.evaluate(fn, arg);
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`timed out waiting${last instanceof Error ? `: ${last.message}` : ""}`);
}
function check(cond, what) {
  if (!cond) throw new Error(`${step}: ${what}`);
}

// ---- the server ----
const server = spawn(bin, ["serve", "--data", data, "--web", dist, "--addr", `127.0.0.1:${port}`], {
  stdio: ["ignore", "pipe", "inherit"],
});
const signInUrl = await new Promise((resolve, reject) => {
  let buf = "";
  server.stdout.on("data", (d) => {
    buf += d;
    process.stdout.write(d);
    const m = buf.match(/Open Patina in a browser: (\S+)/);
    if (m && buf.includes("Patina server on")) resolve(m[1]);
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

// A project with the generated demo slide, made through the API as the
// desktop app would.
step = "set up a project";
const project = await api("POST", "/projects", { name: "Web e2e" });
const pid = project.id ?? project.info?.id;
const slide = (await api("POST", `/projects/${pid}/slides`, { name: "demo", uri: "patina:demo" })).id;
const multiplex = (await api("POST", `/projects/${pid}/slides`, { name: "multiplex", uri: "patina:demo-multiplex" })).id;

// ---- the browser ----
const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
let failed = false;
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(m.text());
  });
  // Every failed API or tile request, by path.
  const failedRequests = [];
  page.on("response", (r) => {
    if (r.status() >= 400 && r.url().includes("/api/")) failedRequests.push(`${r.status()} ${r.request().method()} ${new URL(r.url()).pathname}`);
  });
  // A stand-in for the browser's WebMCP, to see what the page registers.
  await page.addInitScript(() => {
    const tools = new Map();
    window.__webmcp = tools;
    Object.defineProperty(document, "modelContext", {
      value: {
        registerTool(t) {
          tools.set(t.name, t);
          return Promise.resolve();
        },
      },
    });
  });

  step = "sign in with the one-time link";
  await page.goto(signInUrl);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await page.waitForEvent("console", { predicate: (m) => m.text().includes("WebMCP tools registered"), timeout: 30000 }).catch(() => {});
  check(!page.url().includes("sign-in="), "the code stays in the address bar");
  // Signing in runs on the frame after the page first draws.
  await waitFor(page, async () => (await window.patina.run("server.list"))[0]?.signed_in);
  const cookies = await context.cookies();
  const session = cookies.find((c) => c.name === "patina_session");
  check(session && session.httpOnly && session.sameSite === "Strict", "no HttpOnly SameSite=Strict session cookie");
  check(!(await page.evaluate(() => document.cookie)).includes("patina_session"), "page script can read the session");

  step = "window.patina";
  const tools = await page.evaluate(() => window.patina.tools().map((t) => t.name));
  for (const t of ["view_set", "state_get", "server_open_project", "objects_add", "screenshot"]) check(tools.includes(t), `no tool ${t}`);
  check(!tools.includes("file_open_path"), "desktop-only tool offered");
  const servers = await page.evaluate(() => window.patina.run("server.list"));
  check(servers[0].signed_in, `not signed in: ${JSON.stringify(servers)}`);

  step = "WebMCP";
  const registered = await page.evaluate(() => [...window.__webmcp.keys()]);
  check(registered.length === tools.length, `registered ${registered.length} of ${tools.length}`);
  const viaWebMcp = await page.evaluate(() => window.__webmcp.get("server_projects").execute({ server: location.origin }));
  check(typeof viaWebMcp === "string" && viaWebMcp.includes("Web e2e"), `server_projects via WebMCP: ${viaWebMcp}`);

  step = "the accessible layer";
  const nav = page.getByRole("navigation", { name: "Commands" });
  check((await nav.locator("button[data-command]").count()) > 10, "few command buttons");
  // Keyboard users reach it with F6 from the viewer; it shows while focused.
  await page.locator("#patina").focus();
  await page.keyboard.press("F6");
  check(await page.evaluate(() => document.getElementById("patina-a11y").contains(document.activeElement)), "F6 does not reach the controls");
  await nav.locator("summary", { hasText: /^View$/ }).focus();
  await page.keyboard.press("Enter");
  const zoomIn = nav.getByRole("button", { name: "Zoom in" });
  check(await zoomIn.isVisible(), "View menu shows no Zoom in button");
  // As in the desktop menus: greyed out with the reason while no slide is open.
  await page.waitForFunction(() => document.querySelector('button[data-command="view.zoom-in"]')?.getAttribute("aria-disabled") === "true", null, { timeout: 5000 });
  check(/slide/.test((await zoomIn.getAttribute("title")) || ""), "a disabled button gives no reason");
  check((await nav.locator("button[aria-pressed]").count()) > 0, "no toggle button has aria-pressed");
  check((await page.getByRole("status").count()) >= 1, "no live status region");
  writeFileSync(join(out, "web-a11y.yml"), await page.locator("#patina-a11y").ariaSnapshot());
  await page.screenshot({ path: join(out, "web-a11y.png") });
  await zoomIn.press("Enter");
  await page.waitForFunction(() => document.getElementById("patina-status").textContent.includes("Zoom in: not available"));
  await page.keyboard.press("F6");

  step = "open the project and slide";
  await page.screenshot({ path: join(out, "web-start.png") });
  await page.evaluate(([o, p]) => window.patina.act("server.open-project", { server: o, project: p }), [origin, pid]);
  await page.evaluate(() => window.patina.call("wait"));
  await page.screenshot({ path: join(out, "web-project.png") });
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.evaluate(() => window.patina.call("wait"));
  await page.screenshot({ path: join(out, "web-project-1024.png") });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));
  const state = await page.evaluate(() => window.patina.state());
  check(state.slide, `no slide open: ${JSON.stringify(state).slice(0, 300)}`);
  // The starting view: the card open, the slide whole and centred beside it
  // (e2e/overnight/start-view-web.mjs checks more sizes).
  check(!state.hidden_layers.includes("AnnotationPanel"), "the card starts folded");
  check(state.hidden_layers.includes("SlidePanel"), "the slide's details start open");
  {
    const [x0, y0, x1, y1] = state.clear;
    const [cx0, cy0, cx1, cy1] = state.canvas;
    // How far the canvas's centre is from the clear part's.
    const off = [(cx0 + cx1 - x0 - x1) / 2, (cy0 + cy1 - y0 - y1) / 2];
    const fill = Math.max((state.width * state.zoom) / (x1 - x0), (state.height * state.zoom) / (y1 - y0));
    check(fill > 0.9 && fill <= 1, `slide not fitted on open (${fill})`);
    check(Math.abs((state.center[0] - state.width / 2) * state.zoom - off[0]) < 2 && Math.abs((state.center[1] - state.height / 2) * state.zoom - off[1]) < 2, "slide not centred on open");
  }
  await page.screenshot({ path: join(out, "web-slide.png") });
  await page.waitForFunction(() => /Synthetic|demo/.test(document.getElementById("patina-state").textContent), null, { timeout: 10000 });
  const shot = await page.evaluate(() => window.patina.call("screenshot", { max_size: 512 }));
  check(shot.content[0].type === "image", "screenshot tool returned no image");
  writeFileSync(join(out, "web-canvas.png"), Buffer.from(shot.content[0].data, "base64"));

  step = "the address bar follows the viewer";
  await page.waitForFunction((s) => location.hash.includes(`slide=${s}`), slide, { timeout: 5000 });
  check(page.url().includes(`project=${pid}`), `no project in the address: ${page.url()}`);
  await page.evaluate(() => window.patina.act("view.set", { center: [30000, 20000], zoom: 0.05 }));
  await page.waitForFunction(() => /view=30000,20000,0\.05/.test(location.hash), null, { timeout: 5000 }).catch(async (e) => { throw new Error(`address is ${page.url()}; state ${JSON.stringify(await page.evaluate(() => window.patina.state().then((s) => [s.center, s.zoom])))}`); });
  const linked = page.url();

  step = "reload comes back to the same slide and view";
  await page.reload();
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => {
    const s = await window.patina.state();
    return s.slide && s.center && Math.abs(s.center[0] - 30000) < 2 && Math.abs(s.zoom - 0.05) < 1e-3;
  }, undefined, 30000);
  check(page.url() === linked, `the address changed on reload: ${page.url()}`);

  step = "Back returns from the project browser to the slide";
  await page.evaluate(() => window.patina.act("project.browser"));
  await page.waitForFunction((s) => !location.hash.includes("slide="), slide, { timeout: 5000 });
  await page.goBack();
  // Back to the slide and to its view, which the address restores once the
  // slide is drawn (opening finishes in the background on the web).
  await waitFor(page, async (s) => {
    const st = await window.patina.state();
    return st.slide && st.project && st.project.open_slide === s && !st.project.browser && st.center && Math.abs(st.center[0] - 30000) < 2;
  }, slide, 30000);

  step = "a multiplex slide";
  await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), multiplex);
  await page.evaluate(() => window.patina.call("wait"));
  const mstate = await page.evaluate(() => window.patina.state());
  check(mstate.channels?.length === 6, `multiplex slide has ${mstate.channels?.length} channels`);
  const mshot = await page.evaluate(() => window.patina.call("screenshot", { max_size: 512 }));
  writeFileSync(join(out, "web-multiplex.png"), Buffer.from(mshot.content[0].data, "base64"));
  await page.screenshot({ path: join(out, "web-multiplex-page.png") });
  const lit = await page.evaluate(async (b64) => {
    const img = new Image();
    img.src = "data:image/png;base64," + b64;
    await img.decode();
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const g = c.getContext("2d");
    g.drawImage(img, 0, 0);
    const d = g.getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] > 60) n++;
    return n / (d.length / 4);
  }, mshot.content[0].data);
  check(lit > 0.05, `the multiplex slide is dark (${(lit * 100).toFixed(1)}% of pixels lit)`);
  const tileFailures = failedRequests.filter((r) => r.includes("/tiles/"));
  check(!tileFailures.length, `tile requests failed: ${tileFailures.slice(0, 3).join(", ")}`);
  await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));

  // #993: a menu item or button works, or is grey with the reason. Each is
  // pressed in a project with no slides, and with a slide open.
  const bare = await api("POST", "/projects", { name: "Nothing in it" });
  for (const [where, project, open] of [["an empty project", bare.id ?? bare.info?.id, null], ["a slide", pid, slide]]) {
    step = `every menu item works on ${where}, or says why not`;
    const wrong = await page.evaluate(async ([o, project, open]) => {
      const go = async () => {
        await window.patina.act("server.open-project", { server: o, project });
        await window.patina.call("wait");
        if (open) await window.patina.act("project.open-slide", { slide: open });
        await window.patina.call("wait");
      };
      const place = () => JSON.stringify([window.patina.page()?.place.project, window.patina.page()?.place.slide]);
      const frames = () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(r))));
      await go();
      const [at, wrong, seen] = [place(), [], { pressed: 0, grey: 0 }];
      for (const b of document.querySelectorAll("#patina-commands button[data-command]")) {
        const id = b.dataset.command;
        if (/^(server\.sign-out|project\.close|go\.)/.test(id)) continue;
        const c = window.patina.page().commands.find((c) => c.id === id);
        if (!c) continue; // Not in a menu.
        if (c.reason) {
          seen.grey++;
          continue;
        }
        seen.pressed++;
        const shown = () => (window.patina.page().messages ?? []).map((m) => JSON.stringify(m));
        const old = shown();
        const why = await window.patina.act(id, {}).then(() => "", (e) => String(e?.message ?? e));
        await frames();
        const said = `${why} ${shown().filter((m) => !old.includes(m))}`;
        if (/not available|no command|desktop app/i.test(said)) wrong.push(`${b.textContent}: ${said}`);
        if (place() !== at) await go();
      }
      if (seen.pressed < 20 || seen.grey < 10) wrong.push(`only ${JSON.stringify(seen)}`);
      return wrong;
    }, [origin, project, open]);
    check(!wrong.length, wrong.join("\n"));
    await page.screenshot({ path: join(out, `web-${open ? "slide" : "empty"}-pressed.png`) });
  }
  // "Select two shapes first", say, is an answer, and in the console too.
  errors.splice(0, errors.length, ...errors.filter((e) => !e.startsWith("automation: Run(")));
  await page.evaluate(([o, p]) => window.patina.act("server.open-project", { server: o, project: p }), [origin, pid]);
  await page.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), slide);
  await page.evaluate(() => window.patina.call("wait"));

  step = "annotate, and it reaches the server";
  const added = await page.evaluate(() => window.patina.run("objects.add", { rectangle: [100, 100, 600, 400], class: "Tumor" }));
  check(added, "objects.add returned nothing");
  await page.evaluate(() => window.patina.act("project.close"));
  let saved = null;
  for (let i = 0; i < 50 && !saved; i++) {
    const a = await api("GET", `/projects/${pid}/slides/${slide}/annotations`);
    if ((a.features?.features || []).length) saved = a;
    else await new Promise((r) => setTimeout(r, 200));
  }
  check(saved, "the annotation was not saved to the server");

  step = "an agent drives the tab through the server's viewer relay";
  check((await api("GET", "/viewers")).viewers.length === 0, "a tab joined the relay before it was asked to");
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("patina-relay", { detail: { on: true } })));
  let viewers = [];
  for (let i = 0; i < 50 && !viewers.length; i++) {
    viewers = (await api("GET", "/viewers")).viewers;
    if (!viewers.length) await new Promise((r) => setTimeout(r, 200));
  }
  check(viewers.length === 1 && viewers[0].kind === "web", `the tab is not in the relay: ${JSON.stringify(viewers)}`);
  // Follow is off, so it asks first; one "Go there" covers the project, the
  // slide and the region.
  const opening = api("POST", "/viewers/open", { project: pid, slide, region: [0, 0, 4000, 3000] });
  await page.waitForFunction(() => window.patina.page()?.ask, null, { timeout: 20000 });
  await page.evaluate(() => window.patina.act("notes.let-move", { answer: "go" }));
  const opened = await opening;
  check(!opened.isError, `open_in_viewer: ${JSON.stringify(opened)}`);
  const relayShot = await api("POST", "/viewers/call", { tool: "screenshot", arguments: { max_size: 256 } });
  check(relayShot.content?.[0]?.type === "image", `relayed screenshot: ${JSON.stringify(relayShot).slice(0, 300)}`);
  const relayState = await api("POST", "/viewers/call", { tool: "state_get" });
  check(!relayState.isError, `state_get: ${JSON.stringify(relayState).slice(0, 300)}`);
  // The tab offers the browser's tools only: nothing that reaches files.
  const tabTools = (await api("GET", "/viewers/-")).tools.map((t) => t.name);
  check(!tabTools.includes("file_open_path"), "the tab offered file_open_path");
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("patina-relay", { detail: { on: false } })));
  for (let i = 0; i < 50 && viewers.length; i++) {
    viewers = (await api("GET", "/viewers")).viewers;
    if (viewers.length) await new Promise((r) => setTimeout(r, 200));
  }
  check(!viewers.length, "the tab stayed in the relay after it was turned off");

  step = "CSRF";
  const forged = await page.evaluate(async () => (await fetch("/api/v1/groups", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ name: "x", level: "private" }) })).status);
  check(forged === 403, `a write without the CSRF header got ${forged}`);

  step = "sign out";
  // Signing out in the browser goes to the server's front page, which for
  // `patina serve` says how to get a new link.
  await Promise.all([
    page.waitForURL(origin + "/", { timeout: 30000 }),
    page.evaluate(() => window.patina.act("server.sign-out", { server: location.origin })).catch(() => {}),
  ]);
  await page.waitForLoadState();
  check((await page.textContent("main")).includes("patina serve"), "the front page does not explain sign-in links");
  // (The front page's Content-Security-Policy lets no script fetch, so ask
  // with the browser's cookies from outside the page.)
  const after = (await page.request.get(origin + "/api/v1/me")).status();
  check(after === 401, `still signed in after sign-out: ${after}`);

  step = "a spent link explains itself";
  await page.goto(signInUrl);
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await page.evaluate(() => window.patina.ready);
  await waitFor(page, async () => {
    const s = await window.patina.run("server.list");
    return s[0] && !s[0].connecting && /expired or was already used/.test(s[0].error || "");
  }, undefined, 30000);

  step = "patina serve again prints a new link";
  const again = await new Promise((resolve, reject) => {
    const p = spawn(bin, ["serve", "--data", data, "--web", dist, "--addr", `127.0.0.1:${port}`], { stdio: ["ignore", "pipe", "inherit"] });
    let buf = "";
    p.stdout.on("data", (d) => (buf += d));
    p.on("exit", (c) => {
      const m = buf.match(/Open Patina in a browser: (\S+)/);
      if (c === 0 && m && buf.includes("already running")) resolve(m[1]);
      else reject(new Error(`second patina serve exited ${c}: ${buf}`));
    });
    setTimeout(() => reject(new Error("second patina serve did not finish")), 30000);
  });

  step = "a link pasted into the open tab signs in";
  // The page looks at its own place before it hears of the paste (#873):
  // here the address changes first and the event comes later.
  await page.evaluate(async (h) => {
    history.replaceState(null, "", h);
    await new Promise((r) => setTimeout(r, 700));
  }, new URL(again).hash);
  check(page.url().includes("#sign-in="), "the page took a pasted link out of the address before using it");
  await page.evaluate(() => dispatchEvent(new HashChangeEvent("hashchange")));
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await waitFor(page, async () => {
    try {
      const s = await window.patina.run("server.list");
      return s[0] && s[0].signed_in;
    } catch {
      return false;
    }
  }, undefined, 60000);
  check(!page.url().includes("sign-in="), "the pasted code stays in the address bar");

  step = "an old /#sign-in= link still works";
  const old = await api("POST", "/auth/sign-in-link");
  check(old.path.startsWith("/app/#sign-in="), `sign-in links point at ${old.path}`);
  await page.evaluate(() => window.patina.act("server.sign-out", { server: location.origin })).catch(() => {});
  await page.waitForURL(origin + "/", { timeout: 30000 });
  await page.goto("about:blank");
  await page.goto(origin + "/#sign-in=" + old.code);
  await page.waitForURL((u) => u.pathname === "/app/", { timeout: 30000 });
  await page.waitForFunction(() => window.patina, null, { timeout: 120000 });
  await waitFor(page, async () => {
    try {
      return (await window.patina.run("server.list"))[0]?.signed_in;
    } catch {
      return false;
    }
  }, undefined, 60000);

  // ---- a shared server: the HTML sign-in form ----
  const serverBin = join(dirname(bin), process.platform === "win32" ? "patina-server.exe" : "patina-server");
  if (existsSync(serverBin)) {
    step = "sign in with the HTML form";
    const shared = mkdtempSync(join(tmpdir(), "patina-web-shared-"));
    await new Promise((resolve, reject) => {
      const p = spawn(serverBin, ["--data", shared, "user", "add", "eve", "--name", "Eve", "--admin"], {
        env: { ...process.env, PATINA_PASSWORD: "eve-password" },
        stdio: "inherit",
      });
      p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`user add exited ${c}`))));
    });
    const sharedPort = await freePort();
    const sharedOrigin = `http://127.0.0.1:${sharedPort}`;
    // A deployer's settings: the pages and the viewer should both show them.
    writeFileSync(join(shared, "server.toml"), '[site]\naccent = "#8a4b2a"\nnotice = "Research use only."\n');
    const sharedServer = spawn(serverBin, ["--data", shared, "--web", dist, "--addr", `127.0.0.1:${sharedPort}`, "--name", "E2E Lab"], {
      stdio: ["ignore", "pipe", "inherit"],
    });
    try {
      await new Promise((resolve, reject) => {
        let buf = "";
        sharedServer.stdout.on("data", (d) => {
          buf += d;
          if (buf.includes("Patina server on")) resolve();
        });
        sharedServer.on("exit", (c) => reject(new Error(`patina-server exited with ${c}`)));
        setTimeout(() => reject(new Error("patina-server did not start")), 30000);
      });
      const ctx2 = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      const p2 = await ctx2.newPage();
      // The viewer, signed out, sends the page to the sign-in form and
      // comes back to the same address afterwards.
      await p2.goto(sharedOrigin + "/app/#project=nope");
      await p2.waitForURL((u) => u.pathname === "/sign-in", { timeout: 120000 });
      check(new URL(p2.url()).searchParams.get("next") === "/app/#project=nope", `sign-in page lost the address: ${p2.url()}`);
      await p2.screenshot({ path: join(out, "web-sign-in.png") });
      // Filled the way a password manager does: by the autocomplete fields.
      await p2.fill('input[autocomplete="username"]', "eve");
      await p2.fill('input[autocomplete="current-password"]', "eve-password");
      await Promise.all([p2.waitForURL((u) => u.pathname === "/app/", { timeout: 30000 }), p2.click('form[action="/sign-in"] button[type="submit"]')]);
      check(new URL(p2.url()).hash.startsWith("#project=nope"), `not back where it was: ${p2.url()}`);
      await p2.waitForFunction(() => window.patina, null, { timeout: 120000 });
      await waitFor(p2, async () => {
        try {
          const s = await window.patina.run("server.list");
          return s[0]?.signed_in;
        } catch {
          return false;
        }
      }, undefined, 60000);
      const me = await p2.evaluate(async () => (await (await fetch("/api/v1/me")).json()).user.login);
      check(me === "eve", `signed in as ${me}`);

      step = "the viewer keeps the site's look";
      const frame = await p2.evaluate(() => {
        const h = document.querySelector("header.top.app");
        const c = document.getElementById("patina");
        return {
          title: document.title,
          text: h?.textContent || "",
          notice: document.querySelector(".notice.app")?.textContent || "",
          accent: getComputedStyle(document.documentElement).getPropertyValue("--accent").trim(),
          headerBottom: h?.getBoundingClientRect().bottom ?? -1,
          canvasTop: c.getBoundingClientRect().top,
          canvasHeight: c.getBoundingClientRect().height,
        };
      });
      check(frame.title === "E2E Lab", `page title ${frame.title}`);
      check(frame.text.includes("E2E Lab") && frame.text.includes("Eve") && frame.text.includes("Sign out"), `header strip: ${frame.text}`);
      check(frame.notice.includes("Research use only."), `notice: ${frame.notice}`);
      check(frame.accent === "#8a4b2a", `accent ${frame.accent}`);
      check(frame.headerBottom > 0 && frame.canvasTop >= frame.headerBottom - 1 && frame.canvasHeight > 500, `layout ${JSON.stringify(frame)}`);

      step = "an administrator in no group makes a project";
      const made = await p2.evaluate((o) => window.patina.act("server.new-project", { server: o, name: "First project" }), sharedOrigin);
      check(JSON.stringify(made).includes("First project"), `new project: ${JSON.stringify(made)}`);
      await p2.evaluate(() => window.patina.call("wait"));
      await p2.screenshot({ path: join(out, "web-app-frame.png") });

      step = "home: continue where you left off";
      const listed = await (await p2.request.get(sharedOrigin + "/api/v1/projects")).json();
      const first = listed.find((p) => p.name === "First project");
      const added = await p2.request.post(`${sharedOrigin}/api/v1/projects/${first.id}/slides`, {
        headers: { "x-patina-csrf": "1" },
        data: { name: "E2E slide", uri: "patina:demo" },
      });
      check(added.ok(), `add slide: ${added.status()} ${await added.text()}`);
      const slideId = (await added.json()).id;
      await p2.evaluate((s) => window.patina.act("project.open-slide", { slide: s }), slideId);
      await p2.evaluate(() => window.patina.call("wait"));
      // Home from the viewer's strip, then back into the slide from "Continue".
      await Promise.all([p2.waitForURL((u) => u.pathname === "/home", { timeout: 30000 }), p2.click('header.top.app a[href="/home"]')]);
      const home = await p2.textContent("main");
      check(home.includes("Continue") && home.includes("E2E slide") && home.includes("First project"), `home page: ${home}`);
      await p2.screenshot({ path: join(out, "web-home.png"), fullPage: true });
      await Promise.all([p2.waitForURL((u) => u.pathname === "/app/", { timeout: 30000 }), p2.click("a.continue-link")]);
      await p2.waitForFunction(() => window.patina, null, { timeout: 120000 });
      await waitFor(p2, async () => {
        try {
          const s = await window.patina.state();
          return !!s.slide && location.hash.includes("slide=");
        } catch {
          return false;
        }
      }, undefined, 120000);

      step = "File > Sign out";
      // Through the accessible mirror of the menus, by keyboard: open
      // File, then press its Sign out.
      const file = p2.locator("#patina-commands summary", { hasText: /^File$/ });
      await file.focus();
      await file.press("Enter");
      const signOut = p2.locator('#patina-commands button[data-command="server.sign-out-here"]');
      await signOut.focus();
      await Promise.all([p2.waitForURL((u) => u.pathname === "/", { timeout: 30000 }), signOut.press("Enter")]);
      check((await p2.request.get(sharedOrigin + "/api/v1/me")).status() === 401, "still signed in after File > Sign out");

      step = "Sign out in the header strip";
      await p2.goto(sharedOrigin + "/sign-in");
      await p2.fill('input[autocomplete="username"]', "eve");
      await p2.fill('input[autocomplete="current-password"]', "eve-password");
      // Signing in from the front lands on the home page.
      await Promise.all([p2.waitForURL((u) => u.pathname === "/home", { timeout: 30000 }), p2.click('form[action="/sign-in"] button[type="submit"]')]);
      await p2.goto(sharedOrigin + "/app/");
      await p2.waitForSelector("header.top.app button");
      await Promise.all([p2.waitForURL((u) => u.pathname === "/", { timeout: 30000 }), p2.click("header.top.app button")]);
      check((await p2.request.get(sharedOrigin + "/api/v1/me")).status() === 401, "still signed in after the header's Sign out");
      await ctx2.close();
    } finally {
      sharedServer.kill();
    }
  } else {
    console.log(`skipping the HTML sign-in form: no ${serverBin}`);
  }

  step = "page errors";
  // Only the two refusals this script asks for on purpose, and the spent link.
  const expected = [/^403 POST \/api\/v1\/groups$/, /^401 GET \/api\/v1\/me$/, /^401 POST \/api\/v1\/auth\/session$/, /^401 GET \/api\/v1\/server\/me$/];
  const unexpected = failedRequests.filter((r) => !expected.some((e) => e.test(r)));
  check(!unexpected.length, `requests failed:\n${unexpected.join("\n")}`);

  const real = errors.filter((e) => !/favicon|WebGPU|webgpu|GPU stall|Failed to load resource/i.test(e));
  check(!real.length, `page errors:\n${real.join("\n")}`);
  console.log("web e2e: all steps passed");
} catch (e) {
  failed = true;
  console.error(String(e.stack || e));
} finally {
  await browser.close();
  server.kill();
}
process.exit(failed ? 1 : 0);
