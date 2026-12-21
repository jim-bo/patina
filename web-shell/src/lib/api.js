// The server's REST API (/api/v1), signed in with the HttpOnly session
// cookie. Home and the project pages need only this: no wasm.

export class SignInNeeded extends Error {}

const CSRF = { "x-patina-csrf": "1" };

export async function api(path, { method = "GET", body } = {}) {
  const r = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    headers: { ...CSRF, ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (r.status === 401) throw new SignInNeeded("not signed in");
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${await r.text()}`);
  return r.status === 204 ? null : r.json();
}

/// A one-time `#sign-in=CODE` link (from `patina serve`) becomes the
/// session cookie, and the code leaves the address bar.
export async function takeSignInCode() {
  const m = location.hash.match(/^#sign-in=([^&]+)/);
  if (!m) return;
  history.replaceState(null, "", location.pathname + "#/");
  await api("/auth/session", { method: "POST", body: { code: decodeURIComponent(m[1]), client: "Patina web shell" } });
}

/// The server's own sign-in page, which comes back here afterwards.
export function goToSignIn() {
  const next = encodeURIComponent(location.pathname + location.search + location.hash);
  location.assign(`/sign-in?next=${next}`);
}

export const thumbnail = (project, slide) =>
  `/api/v1/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/thumbnail`;
