// node --test scripts/check-secrets.test.mjs
// The keys here are made on the spot, so none is ever written to a file of
// the repository.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { generateKeyPairSync, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { findKey, heldPieces, pushedRevs } from "./check-secrets.mjs";

const script = fileURLToPath(new URL("check-secrets.mjs", import.meta.url));
const pem = generateKeyPairSync("rsa", {
  modulusLength: 2048,
  privateKeyEncoding: { type: "pkcs8", format: "pem" },
  publicKeyEncoding: { type: "spki", format: "pem" },
});
const account = JSON.stringify(
  { type: "service_account", private_key_id: randomBytes(20).toString("hex"), private_key: pem.privateKey },
  null,
  2,
);
const b64 = Buffer.from(account).toString("base64");
const find = (text, held) => findKey(Buffer.from(text), held);

test("a key is found as text, in JSON and in base64", () => {
  assert.match(find(pem.privateKey), /private key/);
  assert.match(find(account), /key/);
  assert.match(find(JSON.stringify({ saved: account })), /key/);
  assert.match(find(`KEY=${b64}`), /base64/);
  assert.match(find(`key: |\n  ${b64.replace(/.{76}/g, "$&\n  ")}`), /base64/);
  assert.match(find(b64.replaceAll("+", "-").replaceAll("/", "_")), /base64/);
});

test("base64 is found wherever the key starts in it", () => {
  for (const before of ["", "a", "ab", "abc"]) {
    assert.match(find(Buffer.from(before + account).toString("base64")), /base64/, `after "${before}"`);
    assert.match(find(Buffer.from(before + pem.privateKey).toString("base64")), /base64/);
  }
});

test("words about keys and public keys are not keys", () => {
  for (const text of [
    pem.publicKey,
    "the file starts with -----BEGIN PRIVATE KEY----- and has a private_key_id",
    '"type": "service_account"',
    randomBytes(50_000).toString("base64"),
  ]) assert.equal(find(text), null);
});

test("a piece of the session's own key is found, in either variable", () => {
  const body = pem.privateKey.replace(/-----[^-]+-----|\s/g, "");
  for (const env of [{ GCP_SA_KEY_B64: b64 }, { GCP_SA_KEY_JSON: account }]) {
    assert.match(find(`x${body.slice(400, 500)}y`, heldPieces(env)), /this session/);
  }
  assert.match(find(b64.slice(900, 1000), heldPieces({ GCP_SA_KEY_B64: b64 })), /this session|base64/);
  assert.deepEqual(heldPieces({}), []);
});

test("deleting a branch checks nothing; a new one checks what the remote lacks", () => {
  const zero = "0".repeat(40);
  assert.equal(pushedRevs(`(delete) ${zero} refs/heads/a ${"1".repeat(40)}\n`, "origin"), null);
  assert.deepEqual(pushedRevs(`refs/heads/a abc refs/heads/a ${zero}\n`, "origin"), ["abc", "--not", "--remotes=origin"]);
});

test("a push is refused, even when a later commit deleted the key", () => {
  const dir = mkdtempSync(join(tmpdir(), "check-secrets-"));
  try {
    const remote = join(dir, "remote.git");
    const work = join(dir, "work");
    const env = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" };
    const git = (...args) => execFileSync("git", ["-C", work, ...args], { env, stdio: "pipe" }).toString();
    execFileSync("git", ["init", "-q", "--bare", remote], { env });
    execFileSync("git", ["init", "-q", "-b", "main", work], { env });
    git("config", "user.email", "test@example.com");
    git("config", "user.name", "Test");
    git("remote", "add", "origin", remote);
    writeFileSync(join(work, ".git/hooks/pre-push"), `#!/bin/sh\nexec node "${script}" --push "$1"\n`, { mode: 0o755 });
    const commit = (text) => {
      writeFileSync(join(work, "a.txt"), text);
      git("add", ".");
      git("commit", "-qm", "change");
    };
    const push = () => spawnSync("git", ["-C", work, "push", "origin", "main"], { env, encoding: "utf8" });

    commit("nothing here");
    assert.equal(push().status, 0);
    commit(b64);
    commit("gone again");
    const refused = push();
    assert.notEqual(refused.status, 0);
    assert.match(refused.stderr, /a\.txt: a private key in base64/);
    assert.ok(!refused.stderr.includes(b64.slice(0, 40)), "the key itself is not printed");
    git("reset", "-q", "--hard", "origin/main");
    commit("still nothing");
    assert.equal(push().status, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
