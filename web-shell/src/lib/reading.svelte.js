// Projects read independently: whether this one is, who has finished which
// slide, and saying so. The server hides what others did until then.
import { api } from "./api.js";
import { me, nameOf, sharingOn } from "./sharing.svelte.js";
import { session } from "./session.svelte.js";

export const reading = $state({ project: null, now: null });

const at = (project) => `/projects/${encodeURIComponent(project)}`;

export async function loadReading(project) {
  if (!project || !sharingOn() || !session.me) return void Object.assign(reading, { project: null, now: null });
  if (reading.project !== project) Object.assign(reading, { project, now: null });
  // Without it nothing is said; the server hides all the same.
  const now = await api(`${at(project)}/reading`).catch(() => null);
  if (reading.project === project) reading.now = now;
}

export async function setReading(project, on) {
  const now = await api(`${at(project)}/reading`, { method: "PUT", body: { on } });
  Object.assign(reading, { project, now });
}

export async function finish(project, slide) {
  const now = await api(`${at(project)}/slides/${encodeURIComponent(slide)}/finish`, { method: "POST", body: {} });
  Object.assign(reading, { project, now });
}

/// The project is read independently.
export const independent = (project) => reading.project === project && !!reading.now?.on;
/// It is, and the person is one who reads.
export const reads = (project) => independent(project) && reading.now.reads;
const who = (slide) => (reading.now?.finished?.[slide] ?? []).map((f) => f.user);
export const iFinished = (slide) => who(slide).some((p) => p.login === me());
const listed = new Intl.ListFormat("en");
/// "You and Ann Archer", or "".
export const finishedBy = (slide) => listed.format(who(slide).map((p) => (p.login === me() ? "You" : nameOf(p))));
/// "Ann Archer and Ben Boyd have", or "".
export function othersDone(slide) {
  const names = who(slide).filter((p) => p.login !== me()).map(nameOf);
  return names.length ? `${listed.format(names)} ${names.length > 1 ? "have" : "has"}` : "";
}
