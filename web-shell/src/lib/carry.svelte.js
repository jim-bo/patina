// Looking for a finding on another CT of the same patient: the job on the
// server that lays the two scans on each other and puts a place to look in
// on the finding (POST /findings/F/carry).
import { api } from "./api.js";
import { route } from "./router.svelte.js";
import { findings, loadFindings } from "./findings.svelte.js";
import { say, tell } from "./shell.svelte.js";

/// The jobs under way, by finding: { id, state, message, scan }.
export const looking = $state({});
const BUSY = ["queued", "running", "cancelling"];
const pause = (ms) => new Promise((go) => setTimeout(go, ms));

/// Look for finding `f` on `scan`, from its mark `i`. `when`: what to call
/// that scan.
export async function carry(f, i, scan, when) {
  const project = route.project;
  const base = `/projects/${encodeURIComponent(project)}/findings/${encodeURIComponent(f.id)}`;
  looking[f.id] = { id: null, state: "queued", message: "", scan: scan.key };
  try {
    let job = await api(`${base}/carry`, { method: "POST", body: { mark: i, study: scan.key.slice("study:".length) } });
    while (BUSY.includes(job.state)) {
      looking[f.id] = { id: job.id, state: job.state, message: job.message, scan: scan.key };
      await pause(1000);
      job = await api(`/jobs/${job.id}`);
    }
    if (job.state === "failed") say(new Error(`No place was found for ${f.name}: ${job.error}. You can outline it there yourself.`));
    if (job.state !== "done") return;
    if (findings.project === project && !findings.drawing) await loadFindings(project);
    tell(`${f.name}: place marked on the ${when}. Nobody has checked it.`);
  } catch (e) {
    say(e);
  } finally {
    delete looking[f.id];
  }
}

export const stopLooking = (f) => looking[f.id]?.id && api(`/jobs/${looking[f.id].id}/cancel`, { method: "POST" }).catch(say);
