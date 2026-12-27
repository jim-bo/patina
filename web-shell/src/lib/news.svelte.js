// What other people did since the person was last there: on which slides of
// which projects, for the cards and tiles, and on the open slide since the
// person last had it open. The server keeps the visits (GET /api/v1/news).
import { api } from "./api.js";
import { me, nameOf } from "./sharing.svelte.js";
import { publicSite, session } from "./session.svelte.js";

export const news = $state({ projects: {} });

/// The open slide, and when the person last had it open before now.
export const visit = $state({ key: null, before: null });
const keyOf = (project, slide) => `${project}/${slide}`;

export async function loadNews() {
  if (publicSite() || !session.me) return;
  try {
    news.projects = (await api("/news")).projects;
  } catch {
    // Marks only: without them everything still works.
  }
}

/// Who did something new on a slide, or anywhere in a project, the latest
/// first.
export function newFrom(project, slide = null) {
  const slides = news.projects[project] ?? {};
  const some = slide ? [slides[slide]].filter(Boolean) : Object.values(slides).sort((a, b) => (a.at < b.at ? 1 : -1));
  const people = some.flatMap((s) => s.people);
  return people.filter((p, i) => people.findIndex((q) => q.login === p.login) === i);
}

const listed = new Intl.ListFormat("en");
export function newWords(people) {
  if (!people.length) return "";
  const names = people.slice(0, 2).map(nameOf);
  const more = people.length - names.length;
  return `New from ${listed.format(more ? [...names, `${more} more`] : names)}`;
}

/// On the open slide: made at `at` by `login` since the last visit. On a
/// first visit nothing is marked, because all of it is new.
export const isNew = (at, login) => !!visit.before && !!at && at > visit.before && login !== me();

const at = (project, slide, what) => `/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/${what}`;

/// The slide is on screen.
export async function onScreen(project, slide) {
  Object.assign(visit, { key: null, before: null });
  const r = await api(at(project, slide, "opened"), { method: "POST" }).catch(() => null);
  if (r) Object.assign(visit, { key: keyOf(project, slide), before: r.before });
}

/// The slide goes from the screen: what happened while it was open is seen.
/// It is sent even when the page is closing.
export function offScreen(project, slide) {
  if (visit.key !== keyOf(project, slide)) return;
  api(at(project, slide, "left"), { method: "POST", keepalive: true }).then(loadNews).catch(() => {});
}
