// The person's own Hugging Face account on a server that takes slides which
// need one (`[slides] own_accounts`): whether it is connected, and which of
// a project's datasets it can read. The token goes to the server once and
// never comes back.
import { api } from "./api.js";
import { session } from "./session.svelte.js";

export const hf = $state({
  /// The dialog is open.
  asked: false,
  /// GET /api/v1/me/hugging-face, for `project`.
  account: null,
  project: null,
});

/// Whether this server has such slides at all.
export const ownAccounts = () => !!session.server?.own_accounts && !!session.me;
/// The datasets of `project` the person can't see yet.
export const closed = (project) => (hf.project === project && hf.account?.datasets.filter((d) => d.access !== "granted")) || [];

export async function loadAccount(project, again = false) {
  if (!ownAccounts()) return;
  const q = new URLSearchParams({ ...(project && { project }), ...(again && { again }) });
  const account = await api(`/me/hugging-face?${q}`);
  Object.assign(hf, { account, project });
}

export async function connect(token) {
  await api("/me/hugging-face", { method: "PUT", body: { token } });
  await loadAccount(hf.project, true);
}

export async function disconnect() {
  await api("/me/hugging-face", { method: "DELETE" });
  await loadAccount(hf.project, true);
}
