// What the site tells visitors about itself (public/privacy, public/terms)
// has to go with what it does (#1109): it said "no accounts" and "we don't
// set cookies" after people could sign in.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
/** A page's words, without its markup. */
const words = (page) =>
  read(`public/${page}/index.html`)
    .replace(/<(script|style|svg)[\s\S]*?<\/\1>|<!--[\s\S]*?-->|<[^>]+>/g, " ")
    .replace(/\s+/g, " ");
const signIn = /^\s*"ACCOUNTS_ORIGIN":\s*"https?:/m.test(read("wrangler.jsonc"));

test("the privacy page says what signing in keeps", { skip: !signIn && "this site has no accounts" }, () => {
  const page = words("privacy");
  assert.doesNotMatch(page, /no accounts|don't set cookies|without accounts/i);
  for (const said of [
    /sign(ing)? in/i, // that one can
    /e-mail address/i, // what is kept of them
    /IP address/,
    /notes/,
    /cookie/i, // that signing in sets one
    /Auth0/, // who else handles it
    /Resend/,
    /Google Cloud/,
    /90 days/, // how long
    /delete/i, // how to have it deleted, and where to ask unseen by others
    /[\w-]+@googlegroups\.com/,
  ]) assert.match(page, said);
});

test("the terms say what goes for accounts", { skip: !signIn && "this site has no accounts" }, () => {
  const page = words("terms");
  assert.match(page, /account/i);
  assert.match(page, /90 days/);
  assert.match(page, /patient/i);
});

test("how long the privacy page says things last is what the code does", () => {
  const repo = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
  const page = words("privacy");
  const server = repo("crates/patina-server/src/server.rs");
  const hours = Number(server.match(/idle_secs: (\d+) \* 3600,/)[1]);
  const days = Number(server.match(/max_secs: (\d+) \* 24 \* 3600,/)[1]);
  const unopened = Number(repo("scripts/gcp-accounts.mjs").match(/idle_days = (\d+)/)[1]);
  assert.match(page, new RegExp(`\\b${hours} hours`));
  assert.match(page, new RegExp(`\\b${days} days`));
  assert.match(page, new RegExp(`\\b${unopened} days`));
});
