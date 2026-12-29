<script>
  // Sets of cells kept beside the slide's current ones, such as another model's: show, switch to,
  // compare, rename and remove them. Every change to what is stored can be undone.
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import Eye from "./Eye.svelte";

  const sets = $derived(viewer.page?.slide?.cell_sets ?? {});
  const kept = $derived(sets.kept ?? []);
  const editable = $derived(!viewOnly());
  // The set being renamed ("" is the current one), and its new name.
  let naming = $state(null);
  let name = $state("");

  const cells = (n) => `${n.toLocaleString()} ${n === 1 ? "cell" : "cells"}`;
  const about = (s) => [s.model !== s.name && s.model, s.kept_at?.split("T")[0]].filter(Boolean).join(" · ");

  function startNaming(id, was) {
    naming = id;
    name = was;
  }
  function rename(e) {
    e.preventDefault();
    if (name.trim()) act("cellsets.rename", { ...(naming ? { id: naming } : {}), name: name.trim() });
    naming = null;
  }
  function lines(r) {
    const reach = r.reach_um == null ? `${Math.round(r.reach_px)} pixels` : `${r.reach_um} µm`;
    return [
      `In both: ${cells(r.both)}`,
      `Only in ${r.current} (current): ${cells(r.only_current)}`,
      `Only in ${r.kept} (kept): ${cells(r.only_kept)}`,
      `Counted as the same cell when the centres are at most ${reach} apart. Neither set is the truth.`,
      r.kappa != null && `Classes of the shared cells: Cohen's kappa ${r.kappa.toFixed(2)}`,
      r.area_known && !r.whole_slide && "Only the area searched for both sets is compared, not the whole slide",
      r.left_out > 0
        ? `${cells(r.left_out)} left out, because they are outside that area`
        : !r.area_known && "Where cells were looked for isn't recorded for both, so all cells are compared",
    ].filter(Boolean);
  }
</script>

{#snippet rename_form(id)}
  {#if naming === id}
    <form class="naming" onsubmit={rename}>
      <!-- svelte-ignore a11y_autofocus -->
      <input type="text" bind:value={name} aria-label="New name" autofocus />
      <button type="submit" class="quiet">Save</button>
      <button type="button" class="quiet" onclick={() => (naming = null)}>Cancel</button>
    </form>
  {/if}
{/snippet}

{#if kept.length || (sets.current && editable)}
  <h3>Sets of cells</h3>
  {#if sets.current}
    <p class="facts"><strong>{sets.current.name}</strong>, {cells(sets.current.cells)}, current</p>
    {#if sets.current.found_by.length > 1}
      <p class="facts">Found by more than one: {sets.current.found_by.map((b) => `${b.cells.toLocaleString()} ${b.model}`).join(", ")}</p>
    {/if}
    {#if editable}
      <div class="row">
        <button type="button" class="quiet" title="Keep these cells as they are now, beside the current ones" onclick={() => act("cellsets.keep")}>Keep a copy</button>
        <button type="button" class="quiet" aria-label="Rename {sets.current.name}, current" onclick={() => startNaming("", sets.current.name)}>Rename</button>
      </div>
      {@render rename_form("")}
    {/if}
  {/if}
  {#if kept.length}
    <ul role="list" aria-label="Kept sets of cells">
      {#each kept as s (s.id)}
        <li>
          <div class="head">
            <Eye on={s.visible} label={s.name} flip={() => act("cellsets.set", { id: s.id, visible: !s.visible })} />
            <i class="dot" style:background={`rgb(${s.color.join(",")})`}></i>
            <strong title={s.name}>{s.name}</strong>
            <small>{cells(s.cells)}</small>
          </div>
          {#if about(s)}<p class="facts">{about(s)}</p>{/if}
          <div class="row">
            {#if editable}
              <button type="button" class="quiet" aria-label="Switch to {s.name}" title="Measure, classify and explore these cells. The current ones are kept as a set" onclick={() => act("cellsets.use", { id: s.id })}>Switch to this</button>
            {/if}
            {#if sets.current}
              <button type="button" class="quiet" aria-label="Compare {s.name} with the current cells" onclick={() => act("cellsets.compare", { id: s.id })}>Compare with current</button>
            {/if}
            {#if editable}
              <button type="button" class="quiet" aria-label="Rename {s.name}" onclick={() => startNaming(s.id, s.name)}>Rename</button>
              <button type="button" class="quiet" aria-label="Remove {s.name}" onclick={() => act("cellsets.remove", { id: s.id })}>Remove</button>
            {/if}
          </div>
          {@render rename_form(s.id)}
          {#if sets.compared?.id === s.id}
            <div role="status">
              {#each lines(sets.compared.result) as line (line)}<p class="facts">{line}</p>{/each}
            </div>
            {#if s.visible && s.shown < s.cells}
              <p class="facts">Shown over the slide: only those {cells(s.shown)}</p>
            {:else if sets.compared.result.only_kept > 0}
              <button type="button" class="quiet" onclick={() => act("cellsets.compare", { id: s.id, select: "only_kept" })}>Show those only in the kept set</button>
            {/if}
            {#if sets.compared.result.only_current > 0}
              <button type="button" class="quiet" onclick={() => act("cellsets.compare", { id: s.id, select: "only_current" })}>Select those only in the current set</button>
            {/if}
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  ul {
    list-style: none;
    margin: 8px 0 0;
    padding: 0;
  }
  li {
    padding: 8px 0;
    border-top: 1px solid var(--line);
  }
  .head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .head strong {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .head small {
    white-space: nowrap;
  }
  .row,
  .naming {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin: 4px 0;
  }
  .naming input {
    flex: 1;
    min-width: 0;
  }
  .facts {
    margin: 2px 0;
  }
</style>
