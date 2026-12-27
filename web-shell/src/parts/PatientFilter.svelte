<script>
  // Which patients are shown, on every tab of the project: how many, and each
  // filter with a way to drop it.
  import { pts, filtering, dropFilter, clearFilters, inWords, many } from "../lib/patients.svelte.js";
  import Icon from "./Icon.svelte";
  const n = $derived(pts.sum?.patients);
</script>

<div class="who">
  <strong role="status">{#if !n}Counting patients…{:else if filtering()}{n.fit.toLocaleString("en")} of {many(n.all, "patient")}{:else}{many(n.all, "patient")}{/if}</strong>
  {#each pts.filters as f (f.field)}
    <button class="chip" aria-label="Drop the filter {inWords(f)}" onclick={() => dropFilter(f.field)}><span>{inWords(f)}</span><Icon name="close" size={14} /></button>
  {/each}
  {#if pts.text.trim()}<button class="chip" aria-label="Drop the search" onclick={() => (pts.text = "")}><span>Name has “{pts.text.trim()}”</span><Icon name="close" size={14} /></button>{/if}
  {#if filtering()}<button class="ghost" onclick={clearFilters}>Show all patients</button>{/if}
</div>

<style>
  .who { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-bottom: 14px; }
  .who strong { margin-right: 6px; font-size: 16px; }
  .chip { display: flex; align-items: center; gap: 6px; max-width: 100%; white-space: normal; text-align: left; border-color: #00a888; background: #0f3a33; border-radius: 16px; padding: 4px 10px 4px 12px; }
  .chip:hover { background: #165046; }
  .chip span { min-width: 0; overflow-wrap: anywhere; } .chip :global(svg) { flex: none; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .who button { min-height: 44px; } .chip { border-radius: 22px; } }
</style>
