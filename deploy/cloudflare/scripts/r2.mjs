// R2 over its S3 API with nothing but Node: list, put a file, read,
// delete.
// Signature version 4, for scripts that run where there is no AWS CLI.
// Set R2_ENDPOINT (https://ACCOUNT.r2.cloudflarestorage.com),
// AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY.
import { createHash, createHmac } from "node:crypto";
import { createReadStream, statSync } from "node:fs";
import { request as https } from "node:https";
import { request as http } from "node:http";

const sha = (s) => createHash("sha256").update(s).digest("hex");
const hmac = (k, s) => createHmac("sha256", k).update(s).digest();
const esc = (s) => encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

/** The headers that sign a request. `now` is an ISO time; the body is not
 * signed (TLS protects it), so a large file is read once. */
export function sign({ method, url, id, secret, now, region = "auto", headers = {}, payload = "UNSIGNED-PAYLOAD" }) {
  const u = new URL(url);
  const at = now.replace(/[-:]|\.\d+/g, "");
  const day = at.slice(0, 8);
  const all = { ...headers, host: u.host, "x-amz-content-sha256": payload, "x-amz-date": at };
  const names = Object.keys(all).sort();
  const query = [...u.searchParams].map(([k, v]) => `${esc(k)}=${esc(v)}`).sort().join("&");
  const canonical = [method, u.pathname, query, ...names.map((n) => `${n}:${all[n]}`), "", names.join(";"), payload].join("\n");
  const scope = `${day}/${region}/s3/aws4_request`;
  const key = [day, region, "s3", "aws4_request"].reduce((k, s) => hmac(k, s), `AWS4${secret}`);
  const signature = hmac(key, ["AWS4-HMAC-SHA256", at, scope, sha(canonical)].join("\n")).toString("hex");
  return { ...all, authorization: `AWS4-HMAC-SHA256 Credential=${id}/${scope}, SignedHeaders=${names.join(";")}, Signature=${signature}` };
}

const TRIES = 5;
/** A single PUT's limit. */
export const MAX_FILE = 5e9;

export function r2(bucket, env = process.env) {
  const { R2_ENDPOINT: endpoint, AWS_ACCESS_KEY_ID: id, AWS_SECRET_ACCESS_KEY: secret } = env;
  if (!endpoint || !id || !secret) throw new Error("set R2_ENDPOINT, AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY");
  const base = `${endpoint.replace(/\/$/, "")}/${bucket}`;

  const send = (method, url, file) =>
    new Promise((ok, fail) => {
      const headers = sign({ method, url, id, secret, now: new Date().toISOString() });
      if (file) headers["content-length"] = statSync(file).size;
      const req = (url.startsWith("http:") ? http : https)(url, { method, headers, timeout: 120_000 }, (res) => {
        const parts = [];
        res.on("data", (d) => parts.push(d));
        res.on("error", fail);
        res.on("end", () => {
          const body = Buffer.concat(parts);
          if (res.statusCode === 200 || res.statusCode === 204) return ok(body);
          const text = body.toString("utf8");
          fail(Object.assign(new Error(`${method} ${new URL(url).pathname}: ${res.statusCode} ${text.slice(0, 300)}`), { status: res.statusCode }));
        });
      });
      req.on("timeout", () => req.destroy(new Error("timed out")));
      req.on("error", fail);
      if (file) createReadStream(file).on("error", fail).pipe(req);
      else req.end();
    });
  const again = async (...args) => {
    for (let i = 1; ; i++) {
      try {
        return await send(...args);
      } catch (e) {
        // A refusal stays one; anything else may pass.
        if (i >= TRIES || (e.status >= 400 && e.status < 500 && e.status !== 429)) throw e;
        await new Promise((r) => setTimeout(r, 1000 * 2 ** i));
      }
    }
  };

  return {
    put: (key, file) => again("PUT", `${base}/${key}`, file),
    get: (key) => again("GET", `${base}/${key}`),
    remove: (key) => again("DELETE", `${base}/${key}`),
    json: async (key) => JSON.parse(await again("GET", `${base}/${key}`)),
    /** Every object under `prefix`: `[{ key, size, at }]`, `at` when it was put. */
    async list(prefix) {
      const out = [];
      let token = "";
      do {
        const q = new URLSearchParams({ "list-type": "2", prefix, ...(token ? { "continuation-token": token } : {}) });
        const xml = (await again("GET", `${base}?${q}`)).toString("utf8");
        for (const [, c] of xml.matchAll(/<Contents>(.*?)<\/Contents>/gs)) {
          out.push({ key: c.match(/<Key>(.*?)<\/Key>/)[1], size: Number(c.match(/<Size>(\d+)<\/Size>/)[1]), at: Date.parse(c.match(/<LastModified>(.*?)<\/LastModified>/)?.[1]) });
        }
        token = xml.match(/<NextContinuationToken>(.*?)<\/NextContinuationToken>/)?.[1] ?? "";
      } while (token);
      return out;
    },
  };
}
