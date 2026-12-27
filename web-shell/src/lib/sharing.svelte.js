// Who can open a project, sharing it, asking for access, and the people of
// a group. The server decides everything here; the page only offers what
// the person may do.
import { api } from "./api.js";
import { loadProjects } from "./projects.svelte.js";
import { isGuest, publicSite, session } from "./session.svelte.js";

/// What a project can be shared for, by the server's name for it.
export const LEVELS = [
  ["read-only", "Can view"],
  ["read-annotate", "Can annotate"],
  ["read-write", "Can edit"],
];
export const can = (level) => LEVELS.find(([l]) => l === level)?.[1] ?? "No access";
const ORDER = LEVELS.map(([l]) => l);
/// The levels above the group's, which its members have already.
export const above = (level) => LEVELS.filter(([l]) => ORDER.indexOf(l) > ORDER.indexOf(level));

export const sharing = $state({ project: null, now: null, error: null });

/// Projects are shared here at all: on a server with more than one account,
/// and not on a public site.
export const sharingOn = () => !publicSite() && ["anyone", "group"].includes(session.server?.sharing);
/// The person can ask for a project they have a link to.
export const mayAsk = () => sharingOn() && !!session.me && !isGuest();
export const isAdmin = () => !!session.me?.user?.admin;
export const me = () => session.me?.user?.login;

const at = (project, path = "") => `/projects/${encodeURIComponent(project)}/shares${path}`;

export async function loadSharing(project) {
  if (sharing.project !== project) Object.assign(sharing, { project, now: null, error: null });
  try {
    const now = await api(at(project));
    if (sharing.project === project) Object.assign(sharing, { now, error: null });
  } catch (e) {
    if (sharing.project === project) sharing.error = e.message;
  }
}

/// `who` is { user: LOGIN } or { group: NAME }.
export async function share(project, who, level) {
  const now = await api(at(project), { method: "PUT", body: { ...who, level } });
  if (sharing.project === project) sharing.now = now;
  loadProjects();
}

export async function unshare(project, who) {
  await api(at(project, "/remove"), { method: "POST", body: who });
  await loadSharing(project);
  loadProjects();
}

export const askAccess = (project) => api(`/projects/${encodeURIComponent(project)}/access-request`, { method: "POST", body: {} });

/// People (and groups, for a project) by part of a name. `what` is
/// { project } or { group: ID }.
export const findPeople = (q, what) => api(`/people?${new URLSearchParams({ q, ...what })}`);

/// Everyone who has a name of their own on the project: its owner, those it
/// is shared with, then its group where that opens it.
export function faces(now) {
  if (!now) return [];
  const all = [now.owner, ...now.shares.filter((s) => s.user && !s.paused).map((s) => s.user)];
  const open = now.group.level !== "private" || now.shares.some((s) => s.group === now.group.name);
  all.push(...now.members.filter((m) => open || m.role === "owner"));
  return all.filter((p, i) => all.findIndex((q) => q.login === p.login) === i);
}

export const nameOf = (p) => p.display_name || p.login;

// ---- groups ----

const member = (group, login) => `/groups/${group}/members/${encodeURIComponent(login)}`;
export const readGroups = () => api("/groups");
export const readMembers = (group) => api(`/groups/${group}/members`);
export const setMember = (group, login, role) => api(member(group, login), { method: "PUT", body: { role } });
export const dropMember = (group, login) => api(member(group, login), { method: "DELETE" });
/// The person's role in a group.
export const roleIn = (group) => session.me?.groups?.find((m) => m.group.id === group)?.role;

/// What a group's level lets its members do with each other's projects.
export const MEMBERS_CAN = {
  private: "Members see only their own projects, and what is shared with them.",
  "read-only": "Members can view each other's projects.",
  "read-annotate": "Members can view and annotate each other's projects.",
  "read-write": "Members can view, annotate and edit each other's projects.",
};
