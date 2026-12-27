<script>
  // What is on its way to a person's projects, and what came of it: a card
  // at the edge of whatever page they are on, so nobody waits in a dialog.
  import { onMount } from "svelte";
  import { href } from "../lib/router.svelte.js";
  import { jobs, running, only, dismiss, cancel, retry } from "../lib/adding.svelte.js";
  /// Over the viewer, whose tools are at the bottom of a phone's screen.
  let { over = false } = $props();

  /// A slide that takes longer than this gets a word about it.
  const LONG_MS = 6000;
  let now = $state(Date.now());
  onMount(() => {
    const t = setInterval(() => { if (jobs.some(running)) now = Date.now(); }, 1000);
    return () => clearInterval(t);
  });

  const what = (n) => `${n} slide${n === 1 ? "" : "s"}`;
  const scansOf = (n) => `${n} scan${n === 1 ? "" : "s"}`;
  function outcome(job) {
    const [added, had, scans] = [only(job, "added").length, only(job, "existing").length, job.scans?.added ?? 0];
    if (!added && !had && !scans) return "";
    if (!added && !scans) return `Already in ${job.name}.`;
    return `Added ${[added && what(added), scans && scansOf(scans)].filter(Boolean).join(" and ")} to ${job.name}.${had ? ` ${what(had)} already there.` : ""}`;
  }
  const lone = (job) => !job.scans && job.slides.length === 1 && job.slides[0].id;
</script>

{#if jobs.length}
  <aside class={{ over }} aria-label="Slides being added">
    {#each jobs as job (job.key)}
      {@const failed = only(job, "failed")}
      {@const left = only(job, "waiting", "adding").length}
      <div class="job">
        {#if !left && running(job)}
          <p role="status">Adding {scansOf(job.scans.series.length)} to {job.name}…</p>
          <progress aria-label="Scans added to {job.name}"></progress>
        {:else if left}
          <p role="status">
            {job.since ? `Adding slide ${job.slides.length - left + 1} of ${job.slides.length} to ${job.name}…` : `${what(left)} for ${job.name} next`}
          </p>
          <progress max={job.slides.length} value={job.slides.length > 1 ? job.slides.length - left : undefined} aria-label="Slides added to {job.name}"></progress>
          <p class="muted small">{job.since && now - job.since > LONG_MS ? "This one is taking longer than usual. It is still being added." : "You can go on in the meantime."}</p>
          {#if only(job, "waiting").length}<p class="acts"><button onclick={() => cancel(job)}>Cancel</button></p>{/if}
        {:else}
          {#if outcome(job)}<p role="status">{outcome(job)}</p>{/if}
          {#if job.slides.some((s) => s.bare)}<p class="muted small">The outlines published with {job.slides.length === 1 ? "it" : what(job.slides.filter((s) => s.bare).length)} could not be read just now. Add {job.slides.length === 1 ? "it" : "them"} again later to bring the outlines.</p>{/if}
          {#if failed.length}<p class="error" role="alert">{what(failed.length)} could not be added: {failed[0].error}</p>{/if}
          {#if job.scans?.state === "failed"}<p class="error" role="alert">The scans could not be added: {job.scans.error}</p>{/if}
          <p class="acts">
            {#if outcome(job)}
              <a class="button primary" href={lone(job) ? href.slide(job.project, lone(job)) : href.project(job.project)} onclick={() => dismiss(job)}>{lone(job) ? "Open it there" : "Open the project"}</a>
            {/if}
            {#if failed.length || job.scans?.state === "failed"}<button onclick={() => retry(job)}>Try again</button>{/if}
            <button class="ghost" onclick={() => dismiss(job)}>Close</button>
          </p>
        {/if}
      </div>
    {/each}
  </aside>
{/if}

<style>
  aside { position: fixed; z-index: 30; left: calc(var(--rail) + 16px); bottom: 16px; width: min(360px, calc(100vw - 24px)); display: grid; gap: 8px; }
  .job { background: var(--raised); border: 1px solid var(--accent); border-radius: 12px; padding: 12px 14px; box-shadow: 0 6px 24px #000a; }
  p { margin: 0; overflow-wrap: anywhere; }
  progress { width: 100%; height: 8px; margin: 8px 0 4px; accent-color: #6ea8fe; }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 10px; }
  .error { margin-top: 6px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) {
    aside { left: 12px; right: 12px; bottom: calc(var(--tabs) + 12px); width: auto; }
    aside.over { top: 72px; bottom: auto; }
    .acts > * { min-height: 44px; }
  }
</style>
