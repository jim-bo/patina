#!/usr/bin/env node
// Look for private keys, Google service account keys above all, before they
// reach this public repository.
//
//   node scripts/check-secrets.mjs               every tracked file, as it is now
//   node scripts/check-secrets.mjs --range A..B  every file version those commits add
//   node scripts/check-secrets.mjs --push NAME   the commits about to be pushed to
//                                                remote NAME (.githooks/pre-push)
//
// It finds a key as text, as base64 (which ordinary secret scanners may miss,
// and is how a cloud session gets its Google key), and the very key this
// session holds, even a piece of it. It looks at every commit, not only the
// last: a key added and then deleted is still in the history. Commit messages
// are searched too.
//
// It prints where a key is, never the key. If it finds one that was already
// pushed, deleting it is not enough: revoke the key in the Google console.
// Tests: node --test scripts/check-secrets.test.mjs
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Environment variables a cloud session may hold a Google key in. */
const KEY_VARIABLES = ["GCP_SA_KEY_B64", "GCP_SA_KEY_JSON"];

// A PEM key with some of its body, whether its line breaks are real or
// written as \n in JSON. The header alone is not a key.
const PEM = /-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----(?:\\+[nr]|\s)*(?:[A-Za-z0-9+/=]|\\+[nr]|\s){40}/;
// The key id in a service account file: worthless alone, but nobody writes
// one except by copying the file.
const KEY_ID = /\\*"private_key_id\\*"\s*:\s*\\*"[0-9a-f]{40}/;

/** How `text` appears inside base64: one form for each place it can start. */
function base64Forms(text) {
  return [0, 1, 2].map((pad) => {
    const bytes = Buffer.concat([Buffer.alloc(pad), Buffer.from(text)]);
    // The first and last characters also depend on the neighbouring bytes.
    const from = Math.ceil((pad * 8) / 6);
    const to = Math.floor((bytes.length * 8) / 6);
    return bytes.toString("base64").slice(from, to);
  });
}
const ENCODED = ["PRIVATE KEY-----", '"private_key"', '"private_key_id"'].flatMap(base64Forms);

/** Pieces of the keys this session holds, to look for word for word. */
export function heldPieces(env = process.env) {
  const pieces = [];
  for (const name of KEY_VARIABLES) {
    const value = env[name]?.replace(/\s/g, "");
    if (!value || value.length < 200) continue;
    const json = value.startsWith("{") ? env[name] : Buffer.from(value, "base64").toString("utf8");
    const body = json.match(/-----BEGIN[^-]*-----([\s\S]*?)-----END/)?.[1].replace(/\\n|\s/g, "") ?? "";
    for (const text of [value, body]) {
      // Not the first 80: every such key starts alike.
      for (let at = 80; at + 32 <= text.length; at += 32) pieces.push(text.slice(at, at + 32));
    }
  }
  return pieces;
}

/** What kind of key `bytes` holds, or null. */
export function findKey(bytes, held = []) {
  const text = bytes.toString("latin1");
  if (PEM.test(text)) return "a private key";
  if (KEY_ID.test(text)) return "a Google service account key";
  // base64 is often broken into lines, and sometimes uses - and _.
  const joined = text.replace(/\\[nr]|\s/g, "");
  if (ENCODED.some((form) => joined.includes(form))) return "a private key in base64";
  if (held.some((piece) => joined.includes(piece))) return "part of the key this session holds";
  return null;
}

const git = (args, input) => execFileSync("git", args, { input, maxBuffer: 2 ** 31 - 1 });
const lines = (buffer) => buffer.toString().split("\n").filter(Boolean);

/** Check git objects, `[id, what to call it]`. Returns what was found. */
function checkObjects(objects, held) {
  const found = [];
  // In batches, so the largest files do not add up in memory.
  for (let at = 0; at < objects.length; at += 200) {
    const batch = objects.slice(at, at + 200);
    const out = git(["cat-file", "--batch"], batch.map(([id]) => `${id}\n`).join(""));
    let pos = 0;
    for (const [, name] of batch) {
      const end = out.indexOf(10, pos);
      const [, type, size] = out.toString("latin1", pos, end).split(" ");
      if (size === undefined) throw new Error(`git could not read ${name}`);
      const body = out.subarray(end + 1, end + 1 + Number(size));
      pos = end + 2 + Number(size);
      if (type === "tree") continue;
      const kind = findKey(body, held);
      if (kind) found.push(`${name}: ${kind}`);
    }
  }
  return found;
}

/** Everything the commits in `revs` (arguments of git rev-list) bring. */
function objectsIn(revs) {
  return lines(git(["rev-list", "--objects", ...revs])).map((line) => {
    const [id, ...path] = line.split(" ");
    return [id, path.join(" ") || `commit ${id.slice(0, 10)}`];
  });
}

const trackedFiles = () =>
  lines(git(["ls-files", "-s", "--full-name"])).flatMap((line) => {
    const [meta, path] = line.split("\t");
    const [mode, id] = meta.split(" ");
    return mode === "160000" ? [] : [[id, path]];
  });

/** The arguments for git rev-list from what git tells a pre-push hook. */
export function pushedRevs(stdin, remote) {
  const none = /^0+$/;
  const revs = [];
  for (const line of stdin.split("\n").filter(Boolean)) {
    const [, local] = line.split(" ");
    if (!none.test(local)) revs.push(local);
  }
  return revs.length ? [...revs, "--not", `--remotes=${remote}`] : null;
}

async function main(argv) {
  const [mode, value] = argv;
  let objects;
  if (mode === "--range" && value) objects = objectsIn([value]);
  else if (mode === "--push" && value) {
    let stdin = "";
    for await (const chunk of process.stdin) stdin += chunk;
    const revs = pushedRevs(stdin, value);
    objects = revs ? objectsIn(revs) : [];
  } else if (!mode) objects = trackedFiles();
  else throw new Error(`usage: check-secrets.mjs [--range A..B | --push REMOTE]`);

  const found = checkObjects(objects, heldPieces());
  if (!found.length) {
    console.log(`No private keys in ${objects.length} files and commits.`);
    return 0;
  }
  console.error("Private keys must not reach this repository:");
  for (const f of found) console.error(`  ${f}`);
  console.error(
    mode === "--push"
      ? "Nothing was pushed. Take the key out of the commit that added it; a later commit that deletes it is not enough."
      : "If this was pushed, revoke the key first: deleting it from the repository does not undo it.",
  );
  return 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    process.exitCode = await main(process.argv.slice(2));
  } catch (e) {
    console.error(`check-secrets: ${e.message}`);
    process.exitCode = 2;
  }
}
