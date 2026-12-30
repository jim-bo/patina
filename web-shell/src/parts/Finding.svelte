<script>
  // How far a cell detection is, with Stop. It stays at the top of the Cells
  // panel however far that is scrolled, because the buttons that start a run
  // are at the far end of it.
  import { viewer } from "../lib/viewer.svelte.js";
  import { publicSite } from "../lib/session.svelte.js";
  import { finding, follow, leave, running, stop, stopping } from "../lib/detection.svelte.js";
  // One may have been started before this panel was opened.
  $effect(() => {
    if (viewer.status === "ready") follow();
    return leave;
  });
  const pct = $derived(finding.status?.fraction != null ? Math.round(finding.status.fraction * 100) : null);
  const progress = $derived.by(() => {
    const s = finding.status;
    if (stopping()) return "Stopping… Another run can start once this one has ended.";
    if (s?.state === "queued") return s.ahead > 0 ? "Waiting for another run on the server to end" : s.message || "Starting…";
    if (publicSite() && !pct) return "Getting ready, which takes about half a minute";
    return `${s?.task === "measure" ? "Measuring" : "Finding"} cells${pct != null ? `: ${pct}%` : "…"}`;
  });
</script>
{#if running()}
  <div class="finding"><p class="facts">{progress}</p>{#if !stopping()}<button class="quiet" onclick={stop}>Stop</button>{/if}</div>
{/if}
<style>
  .finding { position: sticky; top: 0; z-index: 2; display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 44px; margin: 0 -14px 8px; padding: 4px 14px; background: var(--panel); border-bottom: 1px solid var(--line); }
</style>
