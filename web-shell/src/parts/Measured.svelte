<script>
  // Which of the numbers that Patina measured on scans and slides are shown
  // beside the patients' own. There can be thousands, so each is chosen.
  import { pts, addNumber, dropNumber, hidden, nameOf } from "../lib/patients.svelte.js";
  import Icon from "./Icon.svelte";
  let table = $state("");
  const all = $derived(pts.numbers ?? []);
  const from = $derived(all.find((t) => t.table === table) ?? all[0]);
  const left = $derived(from?.numbers.filter((n) => !pts.measured.includes(n.field)) ?? []);
  function add(e) {
    if (e.currentTarget.value) addNumber(e.currentTarget.value);
    e.currentTarget.value = "";
  }
</script>

{#if all.length}
  <div class="measured" role="group" aria-label="Measured numbers">
    <span>Measured</span>
    {#if all.length > 1}
      <label><span class="sr-only">Measured on</span><select value={from.table} onchange={(e) => (table = e.currentTarget.value)}>{#each all as t (t.table)}<option value={t.table}>{t.name}</option>{/each}</select></label>
    {:else}<strong>{from.name}</strong>{/if}
    <label><span class="sr-only">Add a measurement</span><select onchange={add}><option value="">Add a measurement…</option>{#each left as n (n.field)}<option value={n.field}>{n.label}{n.unit ? `, ${n.unit}` : ""}</option>{/each}</select></label>
    {#each pts.measured as field (field)}
      <button class="chip" aria-label="Stop showing {nameOf(field)}" onclick={() => dropNumber(field)}><span>{nameOf(field)}</span><Icon name="close" size={14} /></button>
    {/each}
    {#if pts.measured.length}<label class="only"><input type="checkbox" bind:checked={pts.checked} /> Only what a person checked</label>{/if}
  </div>
  {#each hidden() as field (field)}<p class="none" role="note">No person has checked any of these: {nameOf(field)}.</p>{/each}
{/if}

<style>
  .none { border-left: 3px solid #e9b35a; padding: 2px 0 2px 12px; margin: 0 0 14px; overflow-wrap: anywhere; }
  .measured { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-bottom: 14px; } .measured > span { color: var(--muted); }
  label { flex-direction: row; align-items: center; gap: 6px; max-width: 100%; } select { max-width: 260px; min-width: 0; }
  .chip { display: flex; align-items: center; gap: 6px; max-width: 100%; white-space: normal; text-align: left; border-radius: 16px; padding: 4px 10px 4px 12px; }
  .chip span { min-width: 0; overflow-wrap: anywhere; } .chip :global(svg) { flex: none; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .chip, select, .only { min-height: 44px; } .chip { border-radius: 22px; } select { font-size: 16px; } }
</style>
