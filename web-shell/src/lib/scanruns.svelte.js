// Workflows over the CT series of a project's archive (the template
// ct-anatomy): a model outlines the anatomy, a person accepts the outlines or
// leaves the scan out, and the accepted ones are measured.
import { api } from "./api.js";

export const TEMPLATE = "ct-anatomy";
export const runsAt = (project) => `/projects/${encodeURIComponent(project)}/workflows`;

/// The project's runs, each with its grid.
export async function readRuns(project) {
  const all = await api(`${runsAt(project)}?brief=true`);
  return Promise.all(all.filter((w) => w.template === TEMPLATE).map((w) => api(`${runsAt(project)}/${w.id}`)));
}

/// Every scan of a run: its patient, and the state of each step by its id.
export function scansOf(run) {
  const { steps, cases } = run.grid;
  const states = (s) => Object.fromEntries(steps.map((h, i) => [h.id, s.states[i]]));
  return cases.flatMap((c) => c.slides.map((s) => ({ id: s.id, name: s.name, patient: c.case, states: states(s) })));
}

/// Waits for a person's answer.
export const toCheck = (s) => ["ready", "stale", "sent_back"].includes(s.states.check);

let template = null;
/// The checks a person has to make, or has made, on one scan: a list, for a
/// project may have several runs.
export async function checksOf(project, unit) {
  const out = [];
  for (const run of await readRuns(project)) {
    const scans = scansOf(run);
    const scan = scans.find((s) => s.id === unit);
    if (!scan || !(toCheck(scan) || scan.states.check === "done")) continue;
    template ??= await api(`/workflow-templates/${TEMPLATE}`);
    const step = template.step.find((s) => s.id === "check");
    const wanted = (run.settings.structures ?? template.settings.structures.default).split(",").map((s) => s.trim()).filter(Boolean);
    const next = scans.find((s) => s.id !== unit && toCheck(s));
    out.push({ project, run, unit, scan, step, wanted, next, given: run.answers[unit]?.check });
  }
  return out;
}
