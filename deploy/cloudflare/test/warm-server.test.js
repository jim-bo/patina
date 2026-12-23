// Preparing the catalog on a server: warm-server/warm.sh with a stand-in for
// patina-server, and the upload of what it left (warm-catalog.mjs --from).

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createServer } from "node:http";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { imageId, kept, version, whole } from "../scripts/warm-catalog.mjs";

const at = (p) => fileURLToPath(new URL(p, import.meta.url));

/** A pack of one 4-byte tile. */
function pack() {
  const header = Buffer.from(JSON.stringify({ tiles: 1, thumbnail: false }));
  const b = Buffer.alloc(8 + header.length + 12 + 4);
  b.write("PTP1");
  b.writeUInt32LE(header.length, 4);
  header.copy(b, 8);
  b.writeBigUInt64LE(BigInt(b.length - 4), 8 + header.length);
  b.writeUInt32LE(4, 16 + header.length);
  return b;
}

const run = (file, args, env = {}, cwd) =>
  new Promise((ok) => execFile(file, args, { cwd, env: { ...process.env, ...env } }, (e, out, err) => ok({ code: e?.code ?? 0, out: out + err })));

// Fails an address with "bad" in it always, one with "once" the first time,
// and everything while the file `offline` is there.
const STAND_IN = `#!/usr/bin/env bash
here=$(cd "$(dirname "$0")" && pwd)
while read -r uri; do
  id=$(printf %s "$uri" | sha256sum | cut -c 1-20)
  echo "$uri" >>"$here/asked"
  if [[ -f $here/offline || $uri == *bad* || $uri == *once* && ! -f $here/$id ]]; then
    touch "$here/$id"
    echo '{"image":"'$id'","uri":"'$uri'","ms":1,"error":"no \\\\"luck\\\\""}'
  else
    cp "$here/a.pack" "$3/$id.pack"
    extra=; [[ $uri == *blank* ]] && extra=',"damaged":2'
    echo '{"image":"'$id'","uri":"'$uri'","ms":1,"file":"x","tiles":1,"bytes":9'$extra'}'
  fi
  [[ $uri == *slow* ]] && sleep 30
done
exit 0
`;

function bundle(uris) {
  const dir = mkdtempSync(join(tmpdir(), "warm-server-"));
  cpSync(at("../warm-server/warm.sh"), join(dir, "warm.sh"));
  writeFileSync(join(dir, "patina-server"), STAND_IN);
  chmodSync(join(dir, "patina-server"), 0o755);
  writeFileSync(join(dir, "a.pack"), pack());
  writeFileSync(join(dir, "slides.tsv"), uris.map((u) => `1\t${imageId(u)}\t${u}\n`).join(""));
  const env = { BATCH: "7", MIN_FREE_GB: "0", RETRY_WAIT: "1" };
  return {
    dir,
    warm: (args, more) => run(join(dir, "warm.sh"), args, { ...env, ...more }),
    made: () => readdirSync(join(dir, "packs/overview"), { recursive: true }).filter((f) => f.endsWith(".pack")).length,
    asked: () => readFileSync(join(dir, "asked"), "utf8").trim().split("\n"),
    done: () => rmSync(dir, { recursive: true, force: true }),
  };
}

const uris = Array.from({ length: 20 }, (_, i) => `s3://b/${i}/`);

test("warm.sh makes each slide once, tries failures again, and says what is left", async () => {
  const b = bundle([...uris, "s3://b/bad/", "s3://b/once/", "s3://b/blank/"]);
  const first = await b.warm(["test", "5"]);
  assert.equal(first.code, 0, first.out);
  assert.match(first.out, /5 slides took \d+ s\. All 23 would take/);
  const all = await b.warm(["run"]);
  assert.equal(all.code, 0, all.out);
  assert.match(all.out, /1 not made .* 1 with a blank tile/);
  assert.equal(b.made(), 22);
  const asked = b.asked();
  for (const u of uris) assert.equal(asked.filter((a) => a === u).length, 1);
  assert.equal(asked.filter((a) => a.includes("bad")).length, 3);
  assert.match(readFileSync(join(b.dir, "packs/log/1-of-1.failed.tsv"), "utf8"), /^s3:\/\/b\/bad\/\tno/m);
  assert.ok(!existsSync(join(b.dir, "packs/log/1-of-1.pid")));
  b.done();
});

test("warm.sh waits out a lost connection", async () => {
  const b = bundle(uris);
  writeFileSync(join(b.dir, "offline"), "");
  setTimeout(() => rmSync(join(b.dir, "offline")), 1500);
  const r = await b.warm(["run"]);
  assert.match(r.out, /nothing worked/);
  assert.match(r.out, /finished: 20 slides made/);
  assert.equal(b.made(), 20);
  b.done();
});

test("warm.sh stops when told, goes on after, and splits the work", async () => {
  const b = bundle([...uris.slice(0, 9), "s3://b/slow/", ...uris.slice(9)]);
  assert.match((await b.warm(["start"])).out, /started/);
  assert.match((await b.warm(["start"])).out, /already running/);
  assert.match((await b.warm(["stop"])).out, /^stopped/);
  assert.match((await b.warm(["status"])).out, /not running/);
  assert.equal(b.made(), 10);
  await Promise.all(["1/2", "2/2"].map((PART) => b.warm(["run"], { PART })));
  assert.equal(b.made(), 21);
  assert.equal(b.asked().length, 21);
  b.done();
});

test("only current packs of slides the site shows are uploaded, and only whole ones", async () => {
  const [a, c, d] = uris;
  const now = { file: 2, "file-channels": 1, dicom: 2, "dicom-channels": 1 };
  const files = [`2/${imageId(a)}.pack`, `1/${imageId(c)}.pack`, `2/${imageId(d)}.pack`, `2/${imageId("other")}.pack`, `2/${imageId(a)}.part`, "2"];
  assert.deepEqual(kept(files, uris, new Set([`packs/overview/2/${imageId(d)}.pack`]), now), {
    todo: [{ file: files[0], key: `packs/overview/2/${imageId(a)}.pack` }],
    old: 1,
    unknown: 1,
  });
  const dir = mkdtempSync(join(tmpdir(), "whole-"));
  writeFileSync(join(dir, "a"), pack());
  writeFileSync(join(dir, "b"), pack().subarray(0, -1));
  writeFileSync(join(dir, "c"), "PTP1");
  assert.deepEqual(["a", "b", "c"].map((f) => whole(join(dir, f))), [true, false, false]);
  rmSync(dir, { recursive: true });
});

test("--from uploads a folder, and a second time only what is missing", async () => {
  const dir = mkdtempSync(join(tmpdir(), "from-"));
  await run("node", [at("../scripts/warm-catalog.mjs"), "--slide-list", join(dir, "slides.tsv")]);
  const list = readFileSync(join(dir, "slides.tsv"), "utf8").trim().split("\n").map((l) => l.split("\t"));
  assert.ok(list.length > 70_000);
  const [v, id, uri] = list[0];
  assert.deepEqual([Number(v), id], [version(uri), imageId(uri)]);
  mkdirSync(join(dir, "packs/overview", v), { recursive: true });
  for (const [, image] of list.slice(0, 30)) writeFileSync(join(dir, "packs/overview", v, `${image}.pack`), pack());
  writeFileSync(join(dir, "packs/overview", v, `${list[30][1]}.pack`), "PTP1");

  const store = new Map();
  let puts = 0;
  const s3 = createServer((q, r) => {
    const u = new URL(q.url, "http://x");
    if (q.method === "GET") {
      return r.end(`<R>${[...store].map(([k, n]) => `<Contents><Key>${k}</Key><Size>${n}</Size></Contents>`).join("")}</R>`);
    }
    let n = 0;
    q.on("data", (d) => (n += d.length)).on("end", () => {
      puts++;
      store.set(u.pathname.slice("/bucket/".length), n);
      r.end();
    });
  });
  await new Promise((ok) => s3.listen(0, "127.0.0.1", ok));
  const env = { R2_ENDPOINT: `http://127.0.0.1:${s3.address().port}`, AWS_ACCESS_KEY_ID: "a", AWS_SECRET_ACCESS_KEY: "b" };
  const upload = () => run("node", [at("../scripts/warm-catalog.mjs"), "--bucket", "bucket", "--from", join(dir, "packs")], env, dir);
  const first = await upload();
  assert.match(first.out, /30 packs uploaded, 1 failed/);
  assert.equal(first.code, 1);
  assert.equal(store.get(`packs/overview/${v}/${id}.pack`), pack().length);
  await upload();
  assert.equal(puts, 30);
  s3.close();
  rmSync(dir, { recursive: true });
});
