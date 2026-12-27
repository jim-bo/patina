// The server's REST API (/api/v1), signed in with the HttpOnly session
// cookie. Home, sign-in, terms and the project pages need only this: no
// wasm.

/// A refused call, with the server's stable code (`unauthorized`,
/// `terms_required`, `rate_limited`, ...) and its sentence for people.
export class ApiError extends Error {
  constructor(status, code, message) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export class SignInNeeded extends ApiError {}

const CSRF = { "x-patina-csrf": "1" };

export async function api(path, { method = "GET", body, keepalive, text: asText } = {}) {
  const r = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    keepalive,
    headers: { ...CSRF, ...(body ? { "content-type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (r.ok) return r.status === 204 ? null : asText ? r.text() : r.json();
  const text = await r.text();
  let err = {};
  try {
    err = JSON.parse(text);
  } catch {
    err = { message: text };
  }
  const message = err.message || `${method} ${path}: ${r.status}`;
  if (r.status === 401) throw new SignInNeeded(401, err.error || "unauthorized", message);
  throw new ApiError(r.status, err.error || String(r.status), message);
}

/// A one-time `#sign-in=CODE` link (from `patina serve`) becomes the
/// session cookie, and the code leaves the address bar.
export async function takeSignInCode() {
  const m = location.hash.match(/^#sign-in=([^&]+)/);
  if (!m) return;
  history.replaceState(null, "", location.pathname + "#/");
  await api("/auth/session", { method: "POST", body: { code: decodeURIComponent(m[1]), client: "Patina web" } });
}

export const thumbnail = (project, slide) =>
  `/api/v1/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/thumbnail`;
