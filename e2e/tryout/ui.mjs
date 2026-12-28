#!/usr/bin/env node
// A browser that an agent uses like a person: it acts, then looks at a
// picture. See README.md beside this file.
//
//   node e2e/tryout/ui.mjs NAME phone|laptop open [ADDRESS]
//   node e2e/tryout/ui.mjs NAME phone|laptop ACTION ...
//
// NAME keeps one tester's browser, with its sign-ins and downloads, apart from
// another's. The browser stays open between calls, until `quit`. Pictures go
// to /tmp/patina-tryout/NAME, or to the folder in TRYOUT_DIR.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const USAGE = "node e2e/tryout/ui.mjs NAME phone|laptop ACTION ...";
const [name, kind, action, ...rest] = process.argv.slice(2);
if (!/^[\w-]+$/.test(name ?? "") || !["phone", "laptop"].includes(kind) || !action) {
  console.error(USAGE);
  process.exit(2);
}
const dir = join(process.env.TRYOUT_DIR || join(tmpdir(), "patina-tryout"), name);
const portFile = join(dir, `${kind}.port`);
mkdirSync(join(dir, "downloads"), { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

if (action === "--serve") await serve();
else await ask();

/// Pass the action to the browser that is open, and print what it says.
async function ask() {
  const send = async (args) => {
    const r = await fetch(`http://127.0.0.1:${readFileSync(portFile, "utf8")}`, { method: "POST", body: JSON.stringify(args) });
    return r.text();
  };
  const running = () => send(["ping"]).then(() => true, () => false);
  if (!existsSync(portFile) || !(await running())) {
    if (action !== "open") {
      console.error(`${name}'s ${kind} is not open. Start it with: node e2e/tryout/ui.mjs ${name} ${kind} open ADDRESS`);
      process.exit(1);
    }
    rmSync(portFile, { force: true });
    const log = openSync(join(dir, `${kind}.log`), "a");
    spawn(process.execPath, [fileURLToPath(import.meta.url), name, kind, "--serve"], { detached: true, stdio: ["ignore", log, log] }).unref();
    for (let i = 0; i < 120 && !existsSync(portFile); i++) await sleep(250);
    if (!existsSync(portFile)) {
      console.error(`The browser did not start; see ${join(dir, `${kind}.log`)}`);
      process.exit(1);
    }
  }
  console.log(await send([action, ...rest]));
}

/// The browser itself, listening for actions on this computer only.
async function serve() {
  const { chromium, devices } = createRequire(import.meta.url)("playwright");
  const phone = kind === "phone";
  const proxy = process.env.HTTPS_PROXY && { server: process.env.HTTPS_PROXY, bypass: "localhost,127.0.0.1" };
  const size = phone ? { ...devices["Pixel 7"], deviceScaleFactor: 1.5 } : { viewport: { width: 1440, height: 900 } };
  const context = await chromium.launchPersistentContext(join(dir, `profile-${kind}`), {
    ...size,
    ...(proxy && { proxy }),
    args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
  });

  // What happened that the picture may not show.
  const news = [];
  let chooser;
  const watch = (p) => {
    p.setDefaultTimeout(60_000);
    p.on("dialog", (d) => {
      news.push(`a dialog said: ${d.message()} (answered OK)`);
      d.accept().catch(() => {});
    });
    p.on("download", async (d) => {
      const to = join(dir, "downloads", d.suggestedFilename());
      await d.saveAs(to).catch(() => {});
      news.push(`downloaded ${to}`);
    });
    p.on("filechooser", (c) => {
      chooser = c;
      news.push("a file chooser opened: answer it with `upload FILE`");
    });
  };
  let page = context.pages()[0] ?? (await context.newPage());
  watch(page);
  context.on("page", (p) => {
    page = p;
    watch(p);
    news.push("a new tab opened and is shown now; `tab N` changes tabs");
  });

  const fingers = new WeakMap();
  const touch = async (type, at) => {
    if (!fingers.has(page)) fingers.set(page, await context.newCDPSession(page));
    await fingers.get(page).send("Input.dispatchTouchEvent", { type, touchPoints: at.map(([x, y], id) => ({ x, y, id })) });
  };
  /// Each finger from its place in `from` to that in `to`.
  const swipe = async (from, to) => {
    await touch("touchStart", from);
    for (let i = 1; i <= 12; i++) {
      await touch("touchMove", from.map(([x, y], k) => [x + ((to[k][0] - x) * i) / 12, y + ((to[k][1] - y) * i) / 12]));
      await sleep(16);
    }
    await touch("touchEnd", []);
  };

  const actions = {
    open: async ([address]) => address && page.goto(address, { waitUntil: "domcontentloaded" }),
    back: () => page.goBack(),
    reload: () => page.reload(),
    click: ([x, y]) => (phone ? page.touchscreen.tap(+x, +y) : page.mouse.click(+x, +y)),
    dblclick: async ([x, y]) => {
      if (!phone) return page.mouse.dblclick(+x, +y);
      await page.touchscreen.tap(+x, +y);
      await sleep(80);
      await page.touchscreen.tap(+x, +y);
    },
    rclick: ([x, y]) => page.mouse.click(+x, +y, { button: "right" }),
    hover: ([x, y]) => page.mouse.move(+x, +y, { steps: 4 }),
    longpress: async ([x, y]) => {
      await touch("touchStart", [[+x, +y]]);
      await sleep(800);
      await touch("touchEnd", []);
    },
    drag: async (places) => {
      const [x1, y1, x2, y2] = places.map(Number);
      if (phone) return swipe([[x1, y1]], [[x2, y2]]);
      await page.mouse.move(x1, y1);
      await page.mouse.down();
      await page.mouse.move(x2, y2, { steps: 8 });
      await page.mouse.up();
    },
    pinch: ([x, y, by]) => {
      const from = +by > 1 ? 40 : 140;
      const to = Math.min(170, from * +by);
      return swipe([[+x - from, +y], [+x + from, +y]], [[+x - to, +y], [+x + to, +y]]);
    },
    scroll: async ([x, y, down]) => {
      if (phone) return swipe([[+x, +y]], [[+x, +y - +down]]);
      await page.mouse.move(+x, +y);
      await page.mouse.wheel(0, +down);
    },
    key: async (keys) => {
      for (const k of keys) await page.keyboard.press(k);
    },
    type: (words) => page.keyboard.type(words.join(" "), { delay: 10 }),
    upload: ([file]) => {
      if (!chooser) throw new Error("no file chooser is open");
      return chooser.setFiles(file);
    },
    rotate: () => {
      const { width, height } = page.viewportSize();
      return page.setViewportSize({ width: height, height: width });
    },
    wait: ([seconds]) => sleep(Math.min(60, +seconds) * 1000),
    tab: async ([n]) => {
      const to = context.pages()[+n];
      if (!to) throw new Error(`there is no tab ${n}`);
      page = to;
      await page.bringToFront();
    },
    look: () => {},
  };

  let pictures = 0;
  const answer = async ([what, ...args]) => {
    if (what === "ping") return "";
    if (what === "text") return (await page.evaluate(() => document.body.innerText)).slice(0, 12_000);
    if (!Object.hasOwn(actions, what)) return `There is no action ${what}. There are: ${[...Object.keys(actions), "text", "quit"].join(" ")}`;
    const said = [];
    try {
      await actions[what](args);
      await sleep(what === "look" ? 50 : 900);
    } catch (e) {
      said.push(`problem: ${e.message.split("\n")[0]}`);
    }
    const picture = join(dir, `${kind}-${Date.now()}-${String(++pictures).padStart(3, "0")}.png`);
    // One pixel of the picture is one unit of X and Y.
    await page.screenshot({ path: picture, scale: "css", timeout: 60_000 }).then(
      () => said.push(`picture: ${picture}`),
      (e) => said.push(`problem: no picture: ${e.message.split("\n")[0]}`),
    );
    return [...news.splice(0), `address: ${page.url()}`, `tabs: ${context.pages().length}`, ...said].join("\n");
  };

  const server = createServer(async (request, response) => {
    let body = "";
    for await (const part of request) body += part;
    let asked;
    try {
      asked = JSON.parse(body);
      if (asked[0] !== "quit") return void response.end(await answer(asked));
    } catch (e) {
      return void response.end(`problem: ${e.message.split("\n")[0]}`);
    }
    response.end("closed");
    rmSync(portFile, { force: true });
    await context.close();
    process.exit();
  });
  server.listen(0, "127.0.0.1", () => writeFileSync(portFile, String(server.address().port)));
}
