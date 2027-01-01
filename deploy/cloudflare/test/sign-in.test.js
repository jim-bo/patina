// The front page's Sign in (public/sign-in.js).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { offer, wayIn } from "../public/sign-in.js";

const VISITOR = { anonymous: true, read_only: true, public_site: true };
const URL_ = "/api/v1/auth/oidc/auth0/authorize?client=web";

test("a visitor of a site with accounts can sign in, and comes back to the app", () => {
  assert.deepEqual(wayIn({ ...VISITOR, sign_in_url: URL_ }), { href: `${URL_}&next=%2Fapp%2F`, text: "Sign in" });
});

test("someone signed in is led to their projects", () => {
  assert.deepEqual(wayIn({ public_site: true }), { href: "/app/#/projects", text: "My projects" });
});

test("a site without accounts, or one that doesn't answer, offers neither", () => {
  assert.equal(wayIn(VISITOR), null);
  assert.equal(wayIn(null), null);
});

test("the front page has the link, hidden until there is somewhere to go", async (t) => {
  const page = readFileSync(new URL("../public/index.html", import.meta.url), "utf8");
  assert.match(page, /<header class="top">[^]*<a [^>]*id="sign-in" hidden>[^]*<\/header>/);
  assert.match(page, /import \{ offer \} from "\.\/sign-in\.js";\s*offer\(document\.getElementById\("sign-in"\)\)/);
  const a = { hidden: true };
  t.mock.method(globalThis, "fetch", async () => Response.json({ ...VISITOR, sign_in_url: URL_ }));
  await offer(a);
  assert.equal(a.hidden, false);
  assert.equal(a.textContent, "Sign in");
});
