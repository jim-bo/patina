// Cell detection on a public site, for the slides in a person's own
// projects: whether its server runs it, and how much of it
// (`[limits.detection]` in docs/server.md). Everywhere else the detectors
// themselves say what can run.
import { api } from "./api.js";
import { publicSite, viewOnly } from "./session.svelte.js";
import { act } from "./shell.svelte.js";
import { run } from "./viewer.svelte.js";

const own = $state({ terms: null });

/// Ask again: a run has started, or the slide is another one.
export async function askDetection() {
  if (!publicSite() || viewOnly()) return;
  own.terms = await api("/analysis/detectors").then((r) => r.detection, () => null);
}

/// `{ max_area_mm2, runs_per_day, runs_left }` on a public site.
export const detectionTerms = () => (publicSite() ? own.terms : null);
export const canDetect = () => !publicSite() || (!viewOnly() && !!own.terms?.open);

/// The run that is going, or the last one, as `analysis.status` gives it.
/// `wanted`: the ways to find cells are to be brought into sight.
export const finding = $state({ status: null, wanted: false });
export const stopping = () => finding.status?.state === "cancelling";
export const running = () => ["queued", "running", "cancelling"].includes(finding.status?.state) && finding.status.task !== "embedding";

let timer = null;
let asked = 0;
/// Follow the run until it ends.
export function follow() {
  clearTimeout(timer);
  const mine = ++asked;
  run("analysis.status")
    .then((s) => {
      if (mine !== asked) return;
      finding.status = s;
      if (running()) timer = setTimeout(follow, 700);
    })
    .catch(() => mine === asked && (finding.status = null));
}
export function leave() {
  asked++;
  clearTimeout(timer);
}
/// It says so at once: the run ends only when the part it is at is done.
export async function stop() {
  leave();
  finding.status = { ...finding.status, state: "cancelling" };
  await act("analysis.cancel");
  follow();
}
