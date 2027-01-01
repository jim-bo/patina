// Whose annotations are whose on the open slide: who drew, the colour each
// person has when shapes are coloured by person, and whose are hidden. The
// viewer decides all of it; this reads it and finds people's names.
import { run, viewer } from "./viewer.svelte.js";
import { annotationColor, featureClass } from "./shell.svelte.js";
import { faces, loadSharing, me, nameOf, sharing, sharingOn } from "./sharing.svelte.js";
import { route } from "./router.svelte.js";

export const drew = $state({ people: [] });
const open = $derived(!!viewer.page?.slide);

export async function loadPeople() {
  if (!open) {
    drew.people = [];
    return;
  }
  try {
    drew.people = (await run("objects.people")).people;
  } catch {
    drew.people = [];
  }
  // Names, once there is someone else to name.
  if (drew.people.some((p) => p.login !== me()) && sharingOn() && sharing.project !== route.project) loadSharing(route.project);
}

/// The two people compared on this slide: { first, second, class }.
export const compared = () => viewer.page?.slide?.differ ?? null;
export const byPerson = () => !!viewer.page?.slide?.by_person || !!compared();
const hiddenPeople = () => viewer.page?.slide?.hidden_people ?? [];
export function isShown(login) {
  const two = compared();
  return two ? login === two.first || login === two.second : !hiddenPeople().includes(login);
}
/// The choice is offered with more than one person's shapes here, and while
/// someone is switched off.
export const several = () => drew.people.length > 1 || drew.people.some((p) => hiddenPeople().includes(p.login));

/// What to call someone: "You", their name, or their login.
export function called(login) {
  if (login === me()) return "You";
  const p = sharing.project === route.project && faces(sharing.now).find((p) => p.login === login);
  return p ? nameOf(p) : login;
}

const rgb = (c) => `rgb(${c.join(",")})`;
export const personColor = (p) => rgb(p.color);
const whose = (f) => f.properties?.patina?.owner || f.properties?.patina?.author;
/// The colour a shape has on the slide.
export function shapeColor(f) {
  const p = byPerson() && !f.properties?.catalogLayer && drew.people.find((p) => p.login === whose(f));
  return p ? personColor(p) : annotationColor(featureClass(f));
}
