<script>
  import { m, TYPES, hasCells, cells } from "../lib/state.svelte.js";
  let { style = true } = $props();
  const order = $derived(TYPES.map((t, i) => ({ ...t, i, n: m.slideCounts[i] })).sort((a, b) => (a.i === 0) - (b.i === 0) || b.n - a.n));
  const max = $derived(Math.max(...m.slideCounts));
  const flip = (i) => { m.hiddenTypes = m.hiddenTypes.includes(i) ? m.hiddenTypes.filter((x) => x !== i) : [...m.hiddenTypes, i]; m.cellsOn = true; };
</script>
{#if hasCells()}
  <ul class="types">
    {#each order as t}
      <li><button aria-pressed={!m.hiddenTypes.includes(t.i)} title="Show or hide {t.name}" onclick={() => flip(t.i)}>
        <i class="dot" style:background={m.hiddenTypes.includes(t.i) ? "transparent" : t.color} style:border-color={t.color}></i><span>{t.name}</span><b style:width="{(t.n / max) * 56}px" style:background={t.color}></b><small>{t.n.toLocaleString()}</small></button></li>
    {/each}
  </ul>
  {#if style}<div class="seg" role="group" aria-label="Draw cells as">{#each [["outline", "Outline"], ["fill", "Fill"], ["dot", "Dot"]] as [id, n]}<button aria-pressed={m.cellStyle === id} onclick={() => { m.cellStyle = id; m.cellsOn = true; }}>{n}</button>{/each}</div>{/if}
{:else}<p class="empty">No cells found on this slide yet.</p>{/if}
