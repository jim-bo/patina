<script>
  // The numbers counted from cells that have changed since, and a way to
  // count those again. Undo puts the old ones back.
  import { oldCounts, countCells, stopCounting, many } from "../lib/patients.svelte.js";
  import { org } from "../lib/organise.svelte.js";
  let { may } = $props();
  let busy = $state(null);
  let job = $state(null);
  let failed = $state(null);
  async function again(t) {
    [busy, failed] = [t.id, null];
    const ok = await countCells(t.ask, (j) => (job = j), () => {});
    if (!ok) [failed, org.error] = [org.error, null];
    [busy, job] = [null, null];
  }
</script>

{#each oldCounts() as t (t.id)}
  <p class="old" role="note"><span>{t.name}: the cells on {many(t.slides, "slide")} have changed since they were counted.</span>
    {#if busy === t.id}<span role="status">{job ? `${job.done} of ${many(job.total, "slide")} done` : "Starting…"}</span>{#if job}<button onclick={() => stopCounting(job).catch((e) => (failed = e.message))}>Stop</button>{/if}
    {:else if may}<button disabled={!!busy} onclick={() => again(t)}>Count again</button>{/if}</p>
{/each}
{#if failed}<p class="error" role="alert">{failed}</p>{/if}

<style>
  .old { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; border-left: 3px solid #e9b35a; padding: 2px 0 2px 12px; margin: 0 0 14px; } .old span { min-width: 0; overflow-wrap: anywhere; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { button { min-height: 44px; } }
</style>
