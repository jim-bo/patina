// What workflows ask a person about the slide on screen, such as slide QC's
// accept, rescan or exclude: the steps, the answers, and the next slide that
// waits. Scans have a sheet of their own (scanruns.svelte.js).
import { api } from "./api.js";
import { catalogPage } from "./router.svelte.js";
import { session, viewOnly } from "./session.svelte.js";
import { loadWork, work } from "./places.svelte.js";

export const checks = $state({
  /// The slide that `list` is of.
  of: null,
  list: [],
  error: null,
  /// The slide answered last, to go back to: { project, workflow, slide, name, said }.
  last: null,
});

/// Answers picked and not saved, by project/slide/workflow/step. Only while the
/// page is open, as with drafts.svelte.js; the many answers to a slide's areas
/// also outlive a reload, on this device.
const picked = new Map();
const AT = "patina.judged:";
export function unsaved(key) {
  if (picked.has(key)) return picked.get(key);
  try {
    return JSON.parse(localStorage.getItem(AT + session.me?.user?.login + key)) ?? undefined;
  } catch {
    return undefined;
  }
}
export function keep(key, answers, longer) {
  picked.set(key, answers);
  if (!longer) return;
  try {
    localStorage.setItem(AT + session.me?.user?.login + key, JSON.stringify(answers));
  } catch {} // private windows: for this page only
}
export function forget(key) {
  picked.delete(key);
  try {
    localStorage.removeItem(AT + session.me?.user?.login + key);
  } catch {}
}

export const waits = (step) => step.state !== "done";

/// The person has areas of the slide to judge without knowing what the checks
/// said of them.
export const isBlind = (list) => list.some((c) => c.may_answer && waits(c) && c.items.some((i) => i.type === "areas"));

export async function loadChecks(project, slide) {
  const of = `${project}/${slide}`;
  if (checks.of !== of) Object.assign(checks, { of, list: [], error: null });
  if (!session.me || viewOnly() || !project || !slide || catalogPage(project)) return;
  try {
    const list = await api(`/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/person-steps`);
    if (checks.of === of) Object.assign(checks, { list, error: null });
  } catch (e) {
    if (checks.of === of) checks.error = String(e.message || e);
  }
}

/// The slides of a run that still wait for the person, but for this one.
export const waiting = (project, step, slide) =>
  (work.mine?.tasks ?? []).filter((t) => t.project === project && t.workflow === step.workflow && t.slide !== slide);

/// Keep the answers to a step, then read what is left to do.
export async function answer(project, slide, step, answers) {
  await api(`/projects/${encodeURIComponent(project)}/workflows/${encodeURIComponent(step.workflow)}/answer`, { method: "POST", body: { slide, step: step.step, answers } });
  await loadWork();
}
