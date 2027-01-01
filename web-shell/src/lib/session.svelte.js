// Who is signed in, and what stands between them and their projects:
// signing in, then the server's terms of use. All in the page, from the
// REST API, so nothing waits for the wasm.
import { api, takeSignInCode, SignInNeeded } from "./api.js";
import { clearDrafts } from "./drafts.svelte.js";
import { route } from "./router.svelte.js";

export const session = $state({
  /// loading | sign-in | terms | ready | failed
  stage: "loading",
  /// GET /api/v1/server: name, sign-in methods, providers, terms version.
  server: null,
  /// GET /api/v1/me: user, groups, terms state.
  me: null,
  error: null,
  /// On a public site with accounts: the ids of the person's own projects.
  own: [],
});

const user = () => session.me?.user;
/// Nothing can be changed anywhere here, whoever looks.
const allViewOnly = () => !!(session.server?.anonymous || session.server?.read_only);
/// A site that shows published projects to anyone (`patina-server
/// publish-static`, such as patina.bio), signed in or not.
export const publicSite = () => !!session.server?.public_site || allViewOnly();
/// What is open can only be looked at: all of a public site but a person's
/// own projects.
export const viewOnly = () => allViewOnly() || (!!session.server?.public_site && !session.own.includes(route.project));
/// Signed in on a public site, where projects are made in the page.
export const hasOwn = () => publicSite() && !!session.me;
/// Whether to say so here: to a visitor everywhere, and to someone signed in
/// on what isn't theirs.
export const saysViewOnly = () => publicSite() && (!session.me || (!!route.project && viewOnly()));
/// Benchmarks is for people who are signed in: a public site's visitors don't
/// have it yet.
export const seesBenchmarks = () => !publicSite() || !!session.me;
export const displayName = () => user()?.display_name || user()?.login || "";
export const isGuest = () => (user()?.login ?? "").startsWith("guest-");

/// Where a sign-in with a provider should come back to: this page.
const here = () => location.pathname + location.search + location.hash;

/// Where a visitor of a public site can sign in; null when nobody can, or
/// when they have.
export function signInUrl() {
  const url = session.server?.anonymous && session.server.sign_in_url;
  // Read for what follows the address: the link brings people back to it.
  void [route.name, route.project, route.slide, route.scan, route.dataset, route.query];
  return url ? `${url}&next=${encodeURIComponent(here())}` : null;
}

/// Who the person is and which groups they are in, again: an owner may have
/// added them to one.
export async function refreshMe() {
  if (session.me) session.me = await api("/me").catch(() => session.me);
}

/// Settle the stage from /me. Called at start and after every sign-in.
async function refresh() {
  if (session.server?.anonymous) {
    session.me = null;
    session.stage = "ready";
    return;
  }
  try {
    session.me = await api("/me");
  } catch (e) {
    if (e instanceof SignInNeeded) {
      session.me = null;
      session.stage = "sign-in";
      return;
    }
    throw e;
  }
  const t = session.me.terms;
  session.stage = t && !t.accepted_at ? "terms" : "ready";
}

export async function begin() {
  try {
    session.server = await api("/server").catch(() => null);
    await takeSignInCode().catch((e) => (session.error = e.message));
    await refresh();
  } catch (e) {
    session.stage = "failed";
    session.error = String(e.message || e);
  }
}

/// Sign in with a login and password; throws the server's sentence.
export async function signIn(login, password) {
  await api("/auth/session", { method: "POST", body: { login, password, client: "Patina web" } });
  session.error = null;
  await refresh();
}

export async function signInAsGuest() {
  await api("/auth/session", { method: "POST", body: { guest: true, client: "Patina web" } });
  session.error = null;
  await refresh();
}

/// The provider's sign-in page, which comes back here afterwards.
export function providerUrl(id) {
  return `/api/v1/auth/oidc/${encodeURIComponent(id)}/authorize?client=web&next=${encodeURIComponent(here())}`;
}

export async function acceptTerms(version) {
  await api("/terms/accept", { method: "POST", body: { version } });
  await refresh();
}

export async function signOut() {
  const out = await api("/auth/session", { method: "DELETE" }).catch(() => null);
  clearDrafts();
  // The sign-in provider has a session of its own, and sends us back here
  // once that is over too.
  if (out?.continue) return location.assign(out.continue);
  // The viewer holds the old session's state: start the page afresh.
  location.assign(location.pathname + "#/");
  location.reload();
}
