// node --test deploy/backup.test.mjs
// Needs sqlite3. rclone is replaced by a script that copies folders, so
// nothing leaves this computer.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = join(dirname(fileURLToPath(import.meta.url)), "backup.sh");
const sql = (file, text) => execFileSync("sqlite3", [file, text], { encoding: "utf8" }).trim();
// rclone's sync and copy between folders, without what they leave out.
const RCLONE = '#!/bin/sh\ncase $1 in sync | copy) mkdir -p "$3" && cp -r "$2/." "$3/" ;; esac\n';

test("backs up a project that is open", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "patina-backup-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const data = join(dir, "data");
  mkdirSync(join(data, "projects"), { recursive: true });
  for (const f of ["server.db", "jobs.db", "access.db"]) sql(join(data, f), "create table t(x)");

  // Another program holds the project open, as the server does.
  const project = join(data, "projects", "one.patina");
  const holder = spawn("sqlite3", [project], { stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => holder.kill());
  holder.stdin.write("pragma journal_mode=wal; create table t(x); insert into t values(42); select 'ready';\n");
  await new Promise((done) => holder.stdout.on("data", (d) => String(d).includes("ready") && done()));
  assert.ok(existsSync(`${project}-wal`));

  const bin = join(dir, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "rclone"), RCLONE);
  chmodSync(join(bin, "rclone"), 0o755);
  const out = join(dir, "out");
  execFileSync("bash", [SCRIPT, data, out], { env: { ...process.env, PATH: `${bin}:${process.env.PATH}` } });

  const day = join(out, readdirSync(out)[0]);
  assert.deepEqual(readdirSync(join(day, "projects")), ["one.patina"]);
  assert.equal(sql(join(day, "projects", "one.patina"), "select x from t"), "42");
  assert.deepEqual(readdirSync(day).sort(), ["access.db", "jobs.db", "projects", "server.db"]);
});

test("backs up records that are in a database, with their files", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "patina-backup-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const data = join(dir, "data");
  mkdirSync(join(data, "files"), { recursive: true });
  writeFileSync(join(data, "files", "before"), "1");
  const bin = join(dir, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "rclone"), RCLONE);
  chmodSync(join(bin, "rclone"), 0o755);
  const out = join(dir, "out");
  const run = (env) => execFileSync("bash", [SCRIPT, data, out],
    { env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, ...env }, encoding: "utf8", stdio: "pipe" });

  // Without a word about the database there would be nothing worth keeping.
  assert.throws(() => run({}), /PATINA_DUMP/);
  assert.ok(!existsSync(out));

  // While the database is copied, the server replaces a file.
  const files = join(data, "files");
  run({ PATINA_DUMP: `echo copy; rm ${files}/before; touch ${files}/after` });
  const day = readdirSync(out).find((d) => d !== "files");
  assert.equal(readFileSync(join(out, day, "database.dump"), "utf8"), "copy\n");
  assert.deepEqual(readdirSync(join(out, "files", "files")).sort(), ["after", "before"]);

  // A copy that fails is not a backup.
  assert.throws(() => run({ PATINA_DUMP: "exit 3" }));
});
