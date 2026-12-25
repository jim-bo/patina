// Cell detection on a public site, for the slides in a person's own
// projects: whether its server runs it, and how much of it
// (`[limits.detection]` in docs/server.md). Everywhere else the detectors
// themselves say what can run.
import { api } from "./api.js";
import { publicSite, viewOnly } from "./session.svelte.js";

const own = $state({ terms: null });

/// Ask again: a run has started, or the slide is another one.
export async function askDetection() {
  if (!publicSite() || viewOnly()) return;
  own.terms = await api("/analysis/detectors").then((r) => r.detection, () => null);
}

/// `{ max_area_mm2, runs_per_day, runs_left }` on a public site.
export const detectionTerms = () => (publicSite() ? own.terms : null);
export const canDetect = () => !publicSite() || (!viewOnly() && !!own.terms?.open);
