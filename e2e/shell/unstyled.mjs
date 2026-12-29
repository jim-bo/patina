// The viewer without its stylesheet, and in a window larger than a graphics
// card draws (#772): neither may crash it. At a phone's pixel density.
//
//   scripts/build-web.sh
//   cargo build -p patina-server
//   node e2e/shell/unstyled.mjs
//
// Screenshots go to e2e-out/unstyled-*.png.
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { launchArgs, radiologyServer, signedIn, until } from "../radiology/server.mjs";

const { chromium, devices } = createRequire(import.meta.url)("playwright");
mkdirSync("e2e-out", { recursive: true });
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};
const srv = await radiologyServer({
  fill: async (api) => {
    const p = await api("POST", "/projects", { name: "Demo", description: "A made-up slide." });
    const id = p.id ?? p.info.id;
    await api("POST", `/projects/${id}/slides`, { name: "Demo slide", uri: "patina:demo" });
    return id;
  },
});
const browser = await chromium.launch({ args: launchArgs });
const auth = { authorization: `Bearer ${srv.token}` };
const [slide] = await (await fetch(`${srv.url}/api/v1/projects/${srv.project}/slides`, { headers: auth })).json();
const at = `${srv.url}/app/shell/#/projects/${srv.project}/slides/${slide.id}`;
const ready = (page) => until(page, () => window.patina?.page?.()?.parts?.slide && !document.querySelector(".busy"), null, 40000);
const LARGEST = 8192;
const canvas = (page) => page.evaluate(() => { const c = document.getElementById("patina"); return c && [c.width, c.height]; });

async function part(what, fn) {
  try {
    await fn();
  } catch (e) {
    check(false, `${what}: ${e.stack ?? e}`);
  }
}

await part("without its stylesheet", async () => {
  const { context, page, errors } = await signedIn(browser, srv, devices["Pixel 7"]);
  await page.route("**/*.css", (r) => r.abort());
  await page.goto("about:blank");
  await page.goto(at);
  const said = page.getByRole("alert");
  await said.getByRole("heading", { name: "Patina didn't load completely" }).waitFor({ timeout: 10000 });
  check(true, "without its stylesheet the page says so");
  await page.waitForTimeout(1500);
  check(!errors.length, `and nothing crashes (${errors.join("; ")})`);
  await page.screenshot({ path: "e2e-out/unstyled-says.png" });
  await page.unroute("**/*.css");
  await said.getByRole("button", { name: "Load it again" }).tap();
  await ready(page);
  check(!(await said.count()), "Load it again opens the slide");
  await context.close();
});

await part("the classic page", async () => {
  const { context, page, errors } = await signedIn(browser, srv, devices["Pixel 7"]);
  await page.route("**/*.css", (r) => r.abort());
  await page.goto(`${srv.url}/app/classic.html`);
  await until(page, () => document.getElementById("patina")?.style.maxWidth || window.patina?.ready, null, 40000);
  await page.waitForTimeout(3000);
  const size = await canvas(page);
  check(!errors.length && Math.max(...size) <= LARGEST, `the viewer's own page doesn't crash without one either: canvas ${size} (${errors.join("; ")})`);
  await context.close();
});

await part("a very wide window", async () => {
  const { context, page, errors } = await signedIn(browser, srv, { viewport: { width: 3400, height: 500 }, deviceScaleFactor: 3 });
  await page.goto(at);
  await ready(page);
  await page.waitForTimeout(1000);
  const size = await canvas(page);
  check(!errors.length && size[0] > 7000 && size[0] <= LARGEST, `a window 10200 pixels wide shows the slide: canvas ${size} (${errors.join("; ")})`);
  await context.close();
});

await browser.close();
srv.stop();
console.log(failures.length ? `${failures.length} failed` : "all passed");
process.exit(failures.length ? 1 : 0);
