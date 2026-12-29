// The multiplex slide QC: runs that use it, a lab's own checks of it, and the
// area that is being judged on the slide (crates/patina-core/src/multiplex_qc.rs).
import { api } from "./api.js";
import { runsAt, scansOf } from "./scanruns.svelte.js";

export const USE = "mxif-qc";
export const CHECK = "mxif-qc-check";

/// The faults, with what a person would call them.
export const FAULTS = [
  ["blur", "Out of focus"], ["fold", "Folds"], ["debris", "Debris"], ["glow", "Glow"],
  ["specks", "Antibody specks"], ["dim", "Dim patches"], ["lost", "Lost tissue"], ["weak-stain", "Weak stain"],
];

export const isMultiplex = (slide) => (slide.channel_names?.length ?? 0) > 1;

/// The project's runs of both kinds, each with its grid and its state.
export async function readQcRuns(project) {
  const all = await api(`${runsAt(project)}?brief=true`);
  return Promise.all(all.filter((w) => [USE, CHECK].includes(w.template)).map((w) => api(`${runsAt(project)}/${w.id}`)));
}

/// The jobs on the project's slides that are not over.
export const jobsOf = async (project) => (await api("/jobs")).filter((j) => j.project === project && ["queued", "running"].includes(j.state));

/// The area being judged: { project, slide, x, y, side }.
export const judging = $state({ area: null });

export const percent = (x) => (x == null ? "" : x > 0 && x < 0.01 ? "under 1%" : x < 1 && x > 0.99 ? "over 99%" : `${Math.round(x * 100)}%`);
/// "72%, from 55% to 84%": the range is there with enough slides only.
export const rate = (r) => (r?.share == null ? "not known yet" : percent(r.share) + (r.low == null ? "" : `, from ${percent(r.low)} to ${percent(r.high)}`));

/// The judged areas of a lab's check as a table: where each is, what the
/// person said and what Patina had flagged.
export async function answersOf(project, run) {
  const rows = [["slide", "area", "x", "y", "side", "answer", "markers", "reasons", "flagged for", "by", "at"]];
  for (const { id, name } of scansOf(run)) {
    const { metadata } = await api(`/projects/${project}/slides/${id}`);
    const read = (step) => JSON.parse(metadata.find((m) => m.key === `step:${run.id}:${step}`)?.value ?? "null");
    const [found, said] = [read("checks")?.outputs?._multiplex_qc, read("judge")];
    if (!found || !said) continue;
    said.outputs.areas.forEach((j, n) => {
      const p = found.sample[j.area];
      const flagged = (p.found ?? []).map((f) => [f.fault, ...(f.markers ?? [])].join(" ")).join("; ");
      rows.push([name, n + 1, p.x, p.y, found.side, j.verdict, (j.markers ?? []).join("; "), (j.why ?? []).join("; "), flagged, said.by, said.at]);
    });
  }
  return rows.map((r) => r.map((v) => `"${String(v).replaceAll('"', '""')}"`).join(",")).join("\r\n") + "\r\n";
}
