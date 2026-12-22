// Who is signed in, and what stands between them and their projects:
// signing in, then the server's terms of use. All in the page, from the
// REST API, so nothing waits for the wasm.
import { api, takeSignInCode, SignInNeeded } from "./api.js";

export const session = $state({
  /// loading | sign-in | terms | ready | failed
  stage: "loading",
  /// GET /api/v1/server: name, sign-in methods, providers, terms version.
  server: null,
  /// GET /api/v1/me: user, groups, terms state.
  me: null,
  error: null,
});

const user = () => session.me?.user;
/// A view-only site (`patina-server publish-static`, such as patina.bio):
/// nobody signs in and nothing can be changed.
export const viewOnly = () => !!(session.server?.anonymous || session.server?.read_only);
export const displayName = () => user()?.display_name || user()?.login || "";
export const isGuest = () => (user()?.login ?? "").startsWith("guest-");

/// Where a sign-in with a provider should come back to: this page.
const here = () => location.pathname + location.search + location.hash;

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
  await api("/auth/session", { method: "DELETE" }).catch(() => {});
  // The viewer holds the old session's state: start the page afresh.
  location.assign(location.pathname + "#/");
  location.reload();
}
