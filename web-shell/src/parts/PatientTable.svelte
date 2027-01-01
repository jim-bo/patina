<script>
  // The Patients tab: a row for each patient who fits, with every shared
  // field that anyone has a value for.
  import { pts, loadList, saveList, cell, none, many, hidden, nameOf, unitOf, homeOf, keyOf, PAGE } from "../lib/patients.svelte.js";
  import { ALL, href } from "../lib/router.svelte.js";
  import Imageless from "./Imageless.svelte";
  import Namesakes from "./Namesakes.svelte";
  let { project } = $props();
  const all = $derived(project === ALL);
  // The study is under the patient's name.
  const charts = $derived((pts.sum?.charts ?? []).filter((f) => f.field !== "study"));
  // A number that nobody checked has no chart when only checked ones count.
  // Its column stays, and says so.
  const fields = $derived([...hidden().map((field) => ({ field, label: nameOf(field), bins: [1], unit: unitOf(field) })), ...charts]);
  const isNumber = (f) => f.bins.length > 0;
  function sortBy(field) {
    if (pts.sort === field) pts.down = !pts.down;
    else [pts.sort, pts.down] = [field, false];
  }
  const several = $derived(new Set((pts.list ?? []).map((p) => p.study)).size > 1);
</script>

{#snippet head(field, label, unit, number, note)}
  {@const now = pts.sort === field}
  <th scope="col" class={{ number }} title={note} aria-sort={now ? (pts.down ? "descending" : "ascending") : "none"}>
    <button onclick={() => sortBy(field)}>{label}{now ? (pts.down ? " ↓" : " ↑") : ""}{#if unit}<small>{unit}</small>{/if}</button>
  </th>
{/snippet}

<Namesakes all={pts.sum?.namesakes} />
<Imageless of={pts.sum?.imageless} />
<div class="bar"><label><span class="sr-only">Find a patient</span><input type="search" placeholder="Find a patient by name" bind:value={pts.text} /></label>
  <span class="grow"></span><button onclick={saveList} title="Every patient who fits, with a row for each scan or slide that was measured">Save as a table (CSV)</button></div>
{#if !pts.list}
  <p class="muted">{pts.error ? "" : "Reading the patients…"}</p>
{:else if !pts.list.length}
  <p class="muted">No patient fits.</p>
{:else}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="scroll" tabindex="0" role="region" aria-label="Patients">
    <table>
      <thead><tr>
        {@render head("", "Patient")}
        {#if all}<th scope="col">Projects</th>{/if}
        <th scope="col">Images</th>
        {#each fields as f (f.field)}{@render head(f.field, f.label, isNumber(f) ? f.unit : "", isNumber(f), f.note)}{/each}
      </tr></thead>
      <tbody>
        {#each pts.list as p (keyOf(p))}
          <tr>
            <th scope="row"><a href={href.patient(homeOf(p, project), p)}>{p.id}</a>{#if p.namesakes?.length}<small>{p.study || "No public study"}</small>{:else if several && p.study}<small>{p.study}</small>{/if}</th>
            {#if all}<td>{#each p.projects as at, i (at.id)}{i ? ", " : ""}<a href={href.patient(at.id, p)}>{at.name}</a>{/each}</td>{/if}
            <td>{[p.slides.length && many(p.slides.length, "slide"), p.scans?.length && many(p.scans.length, "scan")].filter(Boolean).join(", ")}</td>
            {#each fields as f (f.field)}
              {@const c = cell(p, f.field)}
              <td class={{ number: isNumber(f) && !c?.odd }}>{#if !c}<span class="muted" title={none(f.field)}>–</span>{:else if c.odd}<em class="muted" title="As published; it doesn't fit the shared field">{c.text}</em>{:else}<span class={{ muted: c.weak }}>{c.text}</span>{#each c.beside ?? [] as b (b)}<small>{b}</small>{/each}{/if}</td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  <p class="muted small foot"><span>{pts.list.length.toLocaleString("en")} of {many(pts.found, "patient")}. A dash is not stated or not measured.{!pts.measured.length ? "" : pts.checked ? " “Not checked” was measured, but no person checked it, so its number is left out." : " “Not checked”: no person has checked the outline or the cells it was measured on."} Several numbers in a cell are of several scans or slides. Words in italics are as published and can't be compared.</span>
    {#if pts.list.length < pts.found}<button disabled={pts.busy} onclick={() => loadList(true)}>Show {Math.min(PAGE, pts.found - pts.list.length)} more</button>{/if}</p>
{/if}

<style>
  .scroll { overflow: auto; border: 1px solid var(--line); border-radius: 10px; max-height: 75vh; }
  table { border-collapse: separate; border-spacing: 0; font-size: 14px; min-width: 100%; }
  th, td { text-align: left; font-weight: 400; padding: 8px 12px; border-bottom: 1px solid #2a2d33; white-space: nowrap; max-width: 260px; overflow: hidden; text-overflow: ellipsis; }
  thead th { position: sticky; top: 0; z-index: 1; background: var(--raised); vertical-align: bottom; font-weight: 600; }
  thead button { background: transparent; border: 0; padding: 0; text-align: inherit; font-weight: 600; white-space: normal; width: max-content; max-width: 150px; }
  th:first-child { position: sticky; left: 0; z-index: 1; background: var(--panel); } thead th:first-child { z-index: 2; background: var(--raised); }
  .number { text-align: right; font-variant-numeric: tabular-nums; }
  small { display: block; color: var(--muted); font-weight: 400; }
  .foot { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { tbody a { display: inline-block; padding: 11px 0; margin: -6px 0; } thead button,  .foot button, .bar button, input { min-height: 44px; } th, td { padding: 8px 10px; } th:first-child { max-width: 150px; } }
</style>
