// A Patina server holding one real CT study from the Imaging Data Commons,
// for the slice viewer's browser checks (series.mjs) and benchmark
// (series-perf.mjs).
//
// Either point at a running server with the study already in a project:
//   RAD_URL=http://127.0.0.1:7391 RAD_TOKEN=... RAD_PROJECT=... RAD_STUDY=...
// or let this start target/debug/patina-server on a fresh data folder
// (RAD_DATA, default a temporary folder; RAD_SERVER_BIN for a release build) with crates/patina-app/dist as
// /app/ and pull RAD_STUDY (default below: COVID-19-NY-SBU, 6 CT series,
// 583 images, 309 MB, CC BY 4.0) from IDC. The first pull downloads IDC's
// index (78 MB) from Google Cloud Storage; a reused RAD_DATA skips both.
// RAD_WEB is another folder to serve as /app/, such as an older build.
// RAD_FILES, a folder of .dcm files, is stored instead of pulling (give its
// Study Instance UID as RAD_STUDY).
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { freePort } from "../port.mjs";

export const DEFAULT_STUDY = "1.3.6.1.4.1.14519.5.2.1.99.1071.83650989815800322384988554552731";

export async function radiologyServer({ bin = process.env.RAD_SERVER_BIN || "target/debug/patina-server", web = process.env.RAD_WEB || "crates/patina-app/dist", fill = null } = {}) {
  const study = process.env.RAD_STUDY || DEFAULT_STUDY;
  if (process.env.RAD_URL) {
    return {
      url: process.env.RAD_URL,
      token: process.env.RAD_TOKEN,
      project: process.env.RAD_PROJECT,
      study,
      data: null,
      stop() {},
    };
  }
  const data = process.env.RAD_DATA || mkdtempSync(join(tmpdir(), "patina-radiology-"));
  mkdirSync(data, { recursive: true });
  const PASSWORD = "a good password";
  if (!existsSync(join(data, "server.db"))) {
    await new Promise((resolve, reject) => {
      const p = spawn(bin, ["--data", data, "user", "add", "rad", "--admin"], {
        env: { ...process.env, PATINA_PASSWORD: PASSWORD },
        stdio: "inherit",
      });
      p.on("exit", (c) => (c === 0 ? resolve() : reject(new Error(`user add exited ${c}`))));
    });
  }
  const port = await freePort();
  const url = `http://127.0.0.1:${port}`;
  const server = spawn(bin, ["--data", data, "--web", web, "--addr", `127.0.0.1:${port}`, "--no-docs"], {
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
  process.on("exit", () => server.kill());
  const login = await (
    await fetch(`${url}/api/v1/auth/login`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ login: "rad", password: PASSWORD, client: "radiology-e2e" }),
    })
  ).json();
  const api = async (method, path, body) => {
    const r = await fetch(url + "/api/v1" + path, {
      method,
      headers: { authorization: `Bearer ${login.token}`, "content-type": "application/json" },
      body: body && JSON.stringify(body),
    });
    if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
    return r.status === 204 ? null : r.json();
  };
  // The project from an earlier run on this data folder, or a new one with
  // the study pulled from IDC.
  const saved = join(data, "radiology-e2e.json");
  let project = existsSync(saved) ? JSON.parse(readFileSync(saved, "utf8")).project : null;
  // Or whatever `fill` puts in a project, giving its id.
  if (!project && fill) {
    project = await fill(api, { url, token: login.token });
    writeFileSync(saved, JSON.stringify({ project }));
  }
  if (!project) {
    const p = await api("POST", "/projects", { name: "Radiology check", description: "One CT study from the Imaging Data Commons." });
    project = p.id ?? p.info?.id;
    if (process.env.RAD_FILES) await storeFolder(url, login.token, project, process.env.RAD_FILES);
    else {
      let job = await api("POST", `/projects/${project}/dicomweb/idc`, { studies: [study] });
      console.error(`pulling ${study} from IDC: ${job.label}`);
      while (job.state === "queued" || job.state === "running") {
        await new Promise((r) => setTimeout(r, 2000));
        job = await api("GET", `/jobs/${job.id}`);
      }
      if (job.state !== "done") throw new Error(`IDC pull ${job.state}: ${job.error ?? ""}`);
    }
    // A slide of the same patient, by its name.
    const [found] = await api("GET", `/projects/${project}/dicomweb/studies?StudyInstanceUID=${study}`);
    await api("POST", `/projects/${project}/slides`, { name: `${found["00100020"].Value[0]} H&E`, uri: "patina:demo" });
    writeFileSync(saved, JSON.stringify({ project }));
  }
  return { url, token: login.token, project, study, data, stop: () => server.kill() };
}

/// Store the DICOM files of a folder in the project's archive.
export async function storeFolder(url, token, project, folder) {
  const parts = [];
  for (const f of readdirSync(folder).filter((f) => f.endsWith(".dcm"))) {
    parts.push(Buffer.from("--rad\r\nContent-Type: application/dicom\r\n\r\n"), readFileSync(join(folder, f)), Buffer.from("\r\n"));
  }
  const r = await fetch(`${url}/api/v1/projects/${project}/dicomweb/studies`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": 'multipart/related; type="application/dicom"; boundary=rad' },
    body: Buffer.concat([...parts, Buffer.from("--rad--\r\n")]),
  });
  if (!r.ok) throw new Error(`storing ${folder}: ${r.status} ${await r.text()}`);
}

/// A browser page signed in to the server (with a one-time sign-in link).
export async function signedIn(browser, srv, contextOptions) {
  const context = await browser.newContext(contextOptions);
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => {
    if (m.type() === "error" || process.env.VERBOSE) console.error(`[page ${m.type()}] ${m.text()}`);
  });
  const link = await fetch(`${srv.url}/api/v1/auth/sign-in-link`, {
    method: "POST",
    headers: { authorization: `Bearer ${srv.token}` },
  }).then((r) => r.json());
  await page.goto(`${srv.url}/app/shell/#sign-in=${link.code}`);
  await page.waitForFunction(() => !location.hash.includes("sign-in="), null, { timeout: 30000 });
  return { context, page, errors };
}

/// window.patina.page().series, once the viewer is up.
export const seriesState = (page) => page.evaluate(() => window.patina?.page?.()?.series ?? null);

export async function until(page, fn, arg, timeout = 120000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const v = await page.evaluate(fn, arg);
      if (v) return v;
    } catch {}
    await new Promise((r) => setTimeout(r, 25));
  }
  throw new Error(`timed out waiting for ${fn}`);
}

export const launchArgs = ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"];
