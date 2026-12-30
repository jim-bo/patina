// The guided tour on the view-only site (patina.bio), end to end, on a
// laptop and on a phone: from the front page's button, through every step as
// a person would do it, to the end; then again with "Do it for me". The real
// Worker (deploy/cloudflare/src/worker.js) answers, with nothing published in R2: a tour
// must need nothing but the site's own files, and change nothing.
//
//   scripts/build-web.sh
//   node e2e/shell/tour.mjs [crates/patina-app/dist] [laptop|phone]
//
// Writes a screenshot of every step to e2e-out/tour-*.png.
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const { chromium } = createRequire(import.meta.url)("playwright");
const dist = process.argv[2] || "crates/patina-app/dist";
const only = process.argv[3];
const out = "e2e-out";
mkdirSync(out, { recursive: true });
const failures = [];
const check = (ok, msg) => {
  if (ok) return;
  failures.push(msg);
  console.error(`FAILED: ${msg}`);
};

// ---- the site ----
const site = mkdtempSync(join(tmpdir(), "patina-tour-site-"));
cpSync("deploy/cloudflare/public", site, { recursive: true });
execFileSync("deploy/cloudflare/scripts/app.sh", [dist, join(site, "app")], { stdio: "inherit" });
execFileSync("python3", ["deploy/cloudflare/scripts/guides.py", join(site, "guides"), "--no-video"], { stdio: "inherit" });
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".json": "application/json" };
const ASSETS = {
  async fetch(request) {
    let path = decodeURIComponent(new URL(request.url).pathname);
    if (path.endsWith("/")) path += "index.html";
    const p = resolve(site, "." + path);
    if (!p.startsWith(site) || !existsSync(p) || !statSync(p).isFile()) return new Response("not found", { status: 404 });
    return new Response(readFileSync(p), { headers: { "content-type": TYPES[extname(p)] ?? "application/octet-stream" } });
  },
};
// A published site with no examples of its own.
const PUBLISHED = {
  "current.json": { format: 1, version: "tour", manifest: "m.json" },
  "m.json": { version: "tour", images: [], projects: [], routes: Object.fromEntries(["server", "projects"].map((n) => [`/api/v1/${n}`, { blob: n, status: 200, content_type: "application/json" }])) },
  server: { name: "Patina server", version: "0.0.0", sign_in: [], single_user: false, providers: [], read_only: true, anonymous: true },
  projects: [],
};
const EMPTY = { get: async (key) => PUBLISHED[key] && { text: async () => JSON.stringify(PUBLISHED[key]), body: new Blob([JSON.stringify(PUBLISHED[key])]).stream() }, put: async (key) => check(false, `${key} was stored`) };
const TILE_SERVER = { getByName: () => ({ fetch: async (r) => (check(false, `the tile server was asked for ${r.url}`), new Response(null, { status: 503 })) }) };
const worker = (await import(pathToFileURL(resolve("deploy/cloudflare/src/worker.js")).href)).default;
const http = createServer(async (req, res) => {
  try {
    if (!["GET", "HEAD"].includes(req.method) && !/\/(opened|events)$/.test(req.url)) check(false, `the tour sent ${req.method} ${req.url}`);
    const r = await worker.fetch(new Request(`http://${req.headers.host}${req.url}`, { method: req.method, headers: req.headers }), { SNAPSHOT: EMPTY, TILES: EMPTY, ASSETS, TILE_SERVER }, { waitUntil: (p) => p?.catch?.(() => {}) });
    res.writeHead(r.status, Object.fromEntries(r.headers));
    res.end(Buffer.from(await r.arrayBuffer()));
  } catch (e) {
    res.writeHead(500);
    res.end(String(e));
  }
});
await new Promise((ok) => http.listen(0, "127.0.0.1", ok));
const origin = `http://127.0.0.1:${http.address().port}`;

// ---- the visitor ----
const browser = await chromium.launch({ args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"] });

/// Everything a person has to see or press is inside the window, and the
/// tour's card covers neither the ring nor what the ring is round.
async function layout(page, where) {
  const wrong = await page.evaluate(() => {
    const box = (e) => e?.getBoundingClientRect();
    const card = document.querySelector(".tour"), ring = document.querySelector(".tour-ring");
    const c = box(card), r = box(ring), bad = [];
    if (c.left < 0 || c.top < 0 || c.right > innerWidth + 1 || c.bottom > innerHeight + 1) bad.push("the card is partly off the window");
    if (document.documentElement.scrollWidth > innerWidth + 1) bad.push("the page scrolls sideways");
    for (const b of card.querySelectorAll("button, a")) {
      const k = box(b);
      if (k.bottom > c.bottom + 1 || k.right > c.right + 1) bad.push(`${b.textContent.trim()} sticks out of the card`);
    }
    const words = card.querySelector(".words");
    if (words && words.scrollHeight > words.clientHeight + 2) bad.push(`the words are cut (${words.scrollHeight} in ${words.clientHeight})`);
    if (r) {
      const x = r.left + r.width / 2, y = r.top + r.height / 2;
      if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) bad.push("the ring is off the window");
      if (x > c.left && x < c.right && y > c.top && y < c.bottom) bad.push("the card covers what to press");
    }
    return bad;
  });
  for (const w of wrong) check(false, `${where}: ${w}`);
}

/// Dragging or zooming either image moves the same tissue the same way on
/// screen in both, though the H&E was scanned at another angle.
async function movesTogether(page, where, phone) {
  const context = page.context();
  const canvas = await page.locator("#patina").boundingBox();
  const { registrations } = JSON.parse(readFileSync(join(site, "guides/tours/alignment.json")));
  const [a, b, c, d, e, f] = registrations[0].transform.matrix;
  const look = async () => {
    const { panes } = await page.evaluate(() => window.patina.run("compare.state", {}));
    const [x, y] = panes[1].center;
    return panes.map((p, k) => ({ at: k ? [a * x + b * y + c, d * x + e * y + f] : p.center, zoom: p.zoom, turned: p.turned, x: canvas.x + p.rect[0] + p.rect[2] / 2, y: canvas.y + p.rect[1] + p.rect[3] / 2 }));
  };
  const first = await look();
  check(Math.abs(first[1].turned - 90) < 1, `${where}: the H&E is turned by ${first[1].turned}`);
  for (const k of [1, 0]) {
    const before = await look();
    const { x, y } = before[k];
    if (phone) {
      const cdp = await context.newCDPSession(page);
      const touch = (type, dx) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: dx === null ? [] : [{ x: x + dx, y, id: 0 }] });
      await touch("touchStart", 0);
      for (let dx = 5; dx <= 60; dx += 5) await touch("touchMove", dx), await page.waitForTimeout(30);
      await touch("touchEnd", null);
    } else {
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x + 60, y, { steps: 8 });
      await page.mouse.up();
    }
    await page.waitForTimeout(800);
    const after = await look();
    const by = [0, 1].map((j) => [0, 1].map((i) => (after[j].at[i] - before[j].at[i]) * before[0].zoom));
    check(by.every(([across, along]) => across < -40 && Math.abs(along) < 1) && Math.abs(by[0][0] - by[1][0]) < 1, `${where}: dragging image ${k + 1} to the right moved the two by ${JSON.stringify(by)}`);
    check(Math.hypot(after[0].at[0] - after[1].at[0], after[0].at[1] - after[1].at[1]) < 1, `${where}: the two show different tissue`);
  }
}

/// The ring stays round what can be seen of the control in the card or tray
/// that scrolls. With the control out of sight a button says which way it is,
/// and brings it back (#929). And the phone's tray can be made taller (#928).
async function outOfSight(page, where, phone) {
  const look = () => page.evaluate(() => {
    const box = (s) => { const r = document.querySelector(s)?.getBoundingClientRect(); return r && { top: r.top, bottom: r.bottom, left: r.left, right: r.right }; };
    const scroll = document.querySelector(".sheet > .scroll, .card.left > .scroll");
    return { ring: box(".tour-ring"), way: box(".tour-way"), says: document.querySelector(".tour-way")?.textContent.trim(), card: box(".sheet > .scroll, .card.left > .scroll"), at: scroll.scrollTop, most: scroll.scrollHeight - scroll.clientHeight };
  });
  const start = await look();
  check(start.ring && !start.way, `${where}: the ring is there to begin with`);
  let hidden = 0;
  for (let i = 0; i <= 12; i++) {
    await page.evaluate((to) => (document.querySelector(".sheet > .scroll, .card.left > .scroll").scrollTop = to), (start.most * i) / 12);
    await page.waitForTimeout(120);
    const { ring, way, card } = await look();
    check(!!ring !== !!way, `${where}: either the ring or the way to it (at ${i} of 12)`);
    for (const [what, r] of [["ring", ring], ["way", way]]) if (r) check(r.top >= card.top - 1 && r.bottom <= card.bottom + 1, `${where}: the ${what} is from ${r.top} to ${r.bottom}, the card from ${card.top} to ${card.bottom} (at ${i} of 12)`);
    if (way) hidden++;
  }
  if (phone) check(hidden > 0, `${where}: the control is never out of sight, so nothing was tried`);
  if (hidden) {
    const back = page.locator(".tour-way");
    if (!(await back.count())) await page.evaluate(() => (document.querySelector(".sheet > .scroll, .card.left > .scroll").scrollTop = 0)), await page.waitForTimeout(150);
    await page.screenshot({ path: join(out, `tour-${phone ? "phone" : "laptop"}-way.png`) });
    await back.click();
    await page.waitForTimeout(900);
    check((await look()).ring, `${where}: the button brings the control back`);
  }
  if (!phone) return;
  const bar = await page.getByRole("button", { name: "Close panel" }).boundingBox();
  const cdp = await page.context().newCDPSession(page);
  const touch = (type, y) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: y === null ? [] : [{ x: bar.x + bar.width / 2, y }] });
  const y = bar.y + bar.height / 2, before = await look();
  await touch("touchStart", y);
  for (let k = 1; k <= 8; k++) await touch("touchMove", y - 10 * k);
  await page.waitForTimeout(200);
  await touch("touchEnd", null);
  await page.waitForTimeout(200);
  const after = await look(), card = await page.locator(".tour").boundingBox();
  check(after.card.top < before.card.top - 40, `${where}: the tray gets taller (${before.card.top}, then ${after.card.top})`);
  check(after.card.top - 28 >= card.y + card.height, `${where}: the tray keeps off the tour's card`);
  // Folded away, the tour is one line.
  await page.getByRole("button", { name: "Fold the tour away" }).tap();
  const shut = page.locator(".tour.shut");
  check((await shut.boundingBox()).height < 60, `${where}: the folded tour is ${(await shut.boundingBox()).height} high`);
  await shut.tap();
}

async function walk(name, viewport, helped) {
  const phone = viewport.width < 600;
  const context = await browser.newContext({ viewport, ...(phone ? { isMobile: true, hasTouch: true } : {}) });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  if (process.env.VERBOSE) page.on("console", (m) => console.error(`[page ${m.type()}] ${m.text()}`));
  const shot = (n) => helped || page.screenshot({ path: join(out, `tour-${name}-${n}.png`) });
  const press = (l) => (phone ? l.tap() : l.click());
  const card = page.getByRole("region", { name: "Guided tour" });
  const heading = card.getByRole("heading");
  try {
    await page.goto(`${origin}/`);
    await shot("front");
    await press(page.getByRole("link", { name: /Take the 2-minute tour/ }));
    await card.waitFor({ timeout: 60000 });
    const steps = JSON.parse(readFileSync(join(site, "guides/tours/alignment.json"))).steps.map((s) => (phone && s.phone ? { ...s, ...s.phone } : s));
    for (const [i, s] of steps.entries()) {
      const where = `${name}, step ${i + 1} (${s.title})`;
      await card.getByRole("heading", { name: s.title, exact: true }).waitFor({ timeout: 20000 });
      await page.waitForTimeout(helped ? 100 : 700);
      if (!helped) {
        await shot(i + 1);
        await layout(page, where);
        if (s.click?.at(-1) === "Opacity") await outOfSight(page, where, phone);
      }
      if (i === steps.length - 1) break;
      if (s.done) {
        if (helped) await press(card.getByRole("button", { name: "Do it for me" }));
        else {
          const ring = page.locator(".tour-ring");
          // Follow the ring, as somebody would who reads nothing.
          for (let n = 0; n < 4; n++) {
            await ring.waitFor({ timeout: 10000 });
            await page.waitForTimeout(400);
            const b = await ring.boundingBox();
            const [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
            if (s.pick && (await page.getByLabel(s.click.at(-1)).isVisible())) await page.getByLabel(s.click.at(-1)).selectOption({ label: s.pick });
            else if (s.on_slide && phone) await pinch(context, page, x, y);
            else if (s.on_slide) {
              await page.mouse.move(x, y);
              for (let k = 0; k < 4; k++) await page.mouse.wheel(0, -120);
            } else if (phone) await page.touchscreen.tap(x, y);
            else await page.mouse.click(x, y);
            await page.waitForTimeout(900);
            if ((await heading.textContent()) !== s.title || !(await card.locator(".todo").count())) break;
          }
        }
        if (s.see) {
          await card.getByRole("button", { name: "Next" }).waitFor({ timeout: 20000 });
          await page.waitForTimeout(helped ? 0 : 1200);
          if (!helped) {
            if (s.title === "Examine the duct") await movesTogether(page, where, phone);
            await shot(`${i + 1}-done`);
            await layout(page, `${where}, done`);
          }
          await press(card.getByRole("button", { name: "Next" }));
        }
      } else {
        if (s.on_slide && !helped) {
          // The wheel may have left the place outside the window.
          const seen = await page.locator(".tour-ring").count();
          const b = seen ? await page.locator(".tour-ring").boundingBox() : { x: 600, y: 300 };
          await page.mouse.move(b.x + 34, b.y + 34, { steps: 5 });
          await page.waitForTimeout(1200);
          await shot(`${i + 1}-lens`);
        }
        await press(card.getByRole("button", { name: "Next" }));
      }
    }
    if (helped) {
      await press(card.getByRole("button", { name: "Start again" }));
      await card.getByRole("heading", { name: steps[0].title }).waitFor({ timeout: 10000 });
      check((await page.evaluate(() => window.patina.run("registration.list", {}))).length === 0, `${name}: starting again keeps the registration`);
    } else {
      await press(card.getByRole("link", { name: "Open a real case" }));
      await page.getByRole("heading", { name: "Learn Patina" }).waitFor({ timeout: 10000 });
      await shot("home");
    }
  } catch (e) {
    check(false, `${name}: ${e.message.split("\n")[0]}`);
    await page.screenshot({ path: join(out, `tour-${name}-failed.png`) }).catch(() => {});
  }
  check(!errors.length, `${name}: page errors: ${errors.join("; ")}`);
  await context.close();
}

async function pinch(context, page, x, y) {
  const cdp = await context.newCDPSession(page);
  const points = (d) => [{ x: x - d, y, id: 0 }, { x: x + d, y, id: 1 }];
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: points(12) });
  for (let d = 14; d <= 44; d += 3) {
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: points(d) });
    await page.waitForTimeout(30);
  }
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}

const SIZES = { laptop: { width: 1280, height: 800 }, phone: { width: 390, height: 780 } };
for (const [name, size] of Object.entries(SIZES)) {
  if (only && only !== name) continue;
  await walk(name, size, false);
  await walk(name, size, true);
}
await browser.close();
http.close();
if (failures.length) {
  console.error(`${failures.length} failed`);
  process.exit(1);
}
console.log("the tour works");
