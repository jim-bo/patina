<script>
  // The Summary tab: a chart for each shared field that anyone has a value
  // for, with survival and one scatter plot between them.
  import { pts, clearFilters, many, filtering } from "../lib/patients.svelte.js";
  import { ALL } from "../lib/router.svelte.js";
  import FieldChart from "./FieldChart.svelte";
  import Imageless from "./Imageless.svelte";
  import Namesakes from "./Namesakes.svelte";
  import Scatter from "./Scatter.svelte";
  import Survival from "./Survival.svelte";
  let { project } = $props();
  const sum = $derived(pts.sum);
  // Follow-up ends for many reasons, so as a number by itself it misleads.
  const charts = $derived(sum.charts.filter((c) => c.field !== "survival-days"));
  const numbers = $derived(charts.filter((c) => c.bins.length));
  $effect(() => {
    // A number just chosen is not counted yet.
    const there = (field) => numbers.some((n) => n.field === field) || pts.measured.includes(field);
    if (numbers.length < 2) return;
    if (!there(pts.x)) pts.x = numbers.find((n) => n.field !== pts.y).field;
    if (!there(pts.y)) pts.y = numbers.find((n) => n.field !== pts.x).field;
  });
</script>

{#if filtering() && !sum.patients.fit}
  <p class="muted">No patient fits all of these. <button onclick={clearFilters}>Show all patients</button></p>
{/if}
<Namesakes all={sum.namesakes} />
<Imageless of={sum.imageless} />
<div class="charts">
  {#each charts.slice(0, 3) as c (c.field)}<FieldChart chart={c} />{/each}
  {#if sum.survival}<Survival />{/if}
  {#if [pts.x, pts.y].every((f) => numbers.some((n) => n.field === f))}<Scatter {project} fields={numbers} />{/if}
  {#each charts.slice(3) as c (c.field)}<FieldChart chart={c} />{/each}
</div>
<p class="muted small">Grey is all {many(sum.patients.all, "patient")}; green is the patients you are looking at, with {many(filtering() ? sum.slides.fit : sum.slides.all, "slide")} and {many(filtering() ? sum.scans.fit : sum.scans.all, "scan")}. Click a bar to filter by it. Values come from the {project === ALL ? "projects'" : "project's"} tables and were matched to shared fields by a program or a person; no pathologist or radiologist has checked the matching.{pts.measured.length ? " Measured numbers are for research, not for care." : ""}</p>

<style>
  .charts { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(min(330px, 100%), 1fr)); align-items: start; grid-auto-flow: dense; margin-bottom: 14px; }
  .charts :global(.card) { background: var(--panel); border: 1px solid var(--line); border-radius: 12px; padding: 14px; height: auto; display: block; min-width: 0; overflow: visible; }
  .charts :global(.card:hover) { border-color: var(--line); }
  .charts :global(h3) { margin: 0 0 10px; font-size: 15px; overflow-wrap: anywhere; }
  .charts :global(.foot) { margin: 6px 0 0; font-size: 13px; color: var(--muted); }
  .charts :global(header) { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 14px; margin-bottom: 10px; } .charts :global(header h3) { flex: 1; margin: 0; white-space: nowrap; }
  .charts :global(header label) { flex-direction: row; align-items: center; gap: 6px; max-width: 100%; } .charts :global(select) { min-width: 0; max-width: 220px; }
  @media (min-width: 740px) { .charts :global(.wide) { grid-column: span 2; } }
  @media (min-width: 1140px) { .charts :global(.wide) { grid-row: span 2; } }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .charts :global(select) { min-height: 44px; font-size: 16px; } }
</style>
