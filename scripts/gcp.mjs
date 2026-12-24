// What the Google Cloud scripts share: signing in without leaving the key
// anywhere, and removing what a run made however it ends.
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
export const say = (text) => console.log(`${new Date().toISOString().slice(11, 19)}  ${text}`);

/** gcloud with its own private settings folder, holding the key if any. */
export function google(options) {
  const env = { ...process.env, CLOUDSDK_CORE_DISABLE_PROMPTS: "1" };
  // A cloud session's placeholder would be used in place of the key.
  delete env.CLOUDSDK_AUTH_ACCESS_TOKEN;
  for (const name of ["GCP_SA_KEY_B64", "GCP_SA_KEY_JSON"]) delete env[name];
  let folder;
  const forget = () => folder && rmSync(folder, { recursive: true, force: true });
  const run = (args, { may_fail = false } = {}) => {
    const r = spawnSync("gcloud", [...args, "--format=json"], { env, encoding: "utf8", maxBuffer: 1e8 });
    if (r.error) throw r.error;
    if (r.status !== 0) {
      if (may_fail) return null;
      throw new Error(`gcloud ${args.slice(0, 3).join(" ")}: ${r.stderr.trim().slice(-1500)}`);
    }
    return r.stdout.trim() ? JSON.parse(r.stdout) : null;
  };
  const text = (args) => {
    const r = spawnSync("gcloud", args, { env, encoding: "utf8" });
    // Its output is a token: say only that it failed.
    if (r.status !== 0) throw new Error(`gcloud ${args.slice(0, 2).join(" ")} failed`);
    return r.stdout.trim();
  };

  if (options.login) {
    if (!options.project) throw new Error("--login needs --project ID");
    env.CLOUDSDK_CORE_PROJECT = options.project;
    return { run, text, forget, project: options.project, account: null };
  }

  const encoded = process.env.GCP_SA_KEY_B64;
  if (!encoded) throw new Error("GCP_SA_KEY_B64 is not set here (a session started before it was saved does not see it)");
  let key;
  try {
    key = JSON.parse(Buffer.from(encoded, "base64").toString("utf8"));
    if (key.type !== "service_account" || !key.private_key) throw new Error();
  } catch {
    // Not the parser's message: it quotes what it read.
    throw new Error("GCP_SA_KEY_B64 is not a service account's JSON key in base64");
  }
  folder = mkdtempSync(join(tmpdir(), "patina-gcp-")); // readable only by us
  if (!relative(ROOT, folder).startsWith("..")) {
    forget();
    throw new Error("the temporary folder is inside the checkout; set TMPDIR to somewhere else");
  }
  try {
    env.CLOUDSDK_CONFIG = folder;
    env.CLOUDSDK_CORE_PROJECT = options.project ?? key.project_id;
    const file = join(folder, "key.json");
    writeFileSync(file, JSON.stringify(key), { mode: 0o600 });
    run(["auth", "activate-service-account", `--key-file=${file}`]);
    rmSync(file);
  } catch (e) {
    forget();
    throw e;
  }
  return { run, text, forget, project: env.CLOUDSDK_CORE_PROJECT, account: key.client_email };
}

/** Cloud Run does not pull from ghcr.io itself: a repository `name` in the
 * project passes images on. Returns the address of `o.image` there. */
export function passOn(gcloud, name, o) {
  const where = [name, `--location=${o.region}`];
  if (!gcloud.run(["artifacts", "repositories", "describe", ...where], { may_fail: true })) {
    gcloud.run([
      "artifacts", "repositories", "create", ...where,
      "--repository-format=docker", "--mode=remote-repository", "--remote-docker-repo=https://ghcr.io",
    ]);
  }
  return `${o.region}-docker.pkg.dev/${gcloud.project}/${name}/jim-bo/${o.image}`;
}

/** Sign in, do `work(gcloud)`, and call `remove(gcloud, o)` whatever happens:
 * an error, Ctrl-C or a stop. With `o.remove`, only remove. */
export async function cleanly(o, remove, work) {
  const gcloud = google(o);
  let stopping = false;
  const stop = () => {
    // A second Ctrl-C must not cut the removal short.
    if (stopping) return;
    stopping = true;
    try {
      remove(gcloud, o);
    } catch (e) {
      console.error(e.message);
    }
    gcloud.forget();
    process.exit(130);
  };
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
  process.on("exit", gcloud.forget);
  try {
    if (o.remove) return remove(gcloud, o);
    try {
      return await work(gcloud);
    } finally {
      remove(gcloud, o);
    }
  } finally {
    gcloud.forget();
  }
}
