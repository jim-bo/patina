<script>
  // The cells by class, biggest first, each shown or hidden on the slide.
  import { viewer } from "../lib/viewer.svelte.js";
  import { ui, act, classColor, hasCells, areTiles, cellsWord } from "../lib/shell.svelte.js";
  let { style = true } = $props();
  const hidden = $derived(new Set(viewer.page?.slide?.hidden_cells ?? []));
  const rows = $derived(Object.entries(ui.summary?.classes ?? {}).sort((a, b) => (a[0] === "") - (b[0] === "") || b[1] - a[1]));
  const max = $derived(Math.max(1, ...rows.map((r) => r[1])));
  const fill = $derived(!!viewer.page?.commands?.find((c) => c.id === "view.fill-detections")?.on);
  const shown = $derived(!!viewer.page?.commands?.find((c) => c.id === "view.detections")?.on);
  const what = $derived(cellsWord());
  async function flip(name) {
    await act("detections.show-class", { class: name, shown: hidden.has(name) });
    if (!shown) act("view.detections");
  }
</script>
{#if !hasCells()}<p class="empty">No cells found on this slide yet.</p>
{:else if !ui.summary}<p class="empty">Reading the {what}…</p>
{:else}
  <ul class="types" aria-label={areTiles() ? "Tiles by class" : "Cells by class"}>
    {#each rows as [name, n] (name)}
      <li><button aria-pressed={!hidden.has(name)} title="Show or hide {name || `unclassified ${what}`}" onclick={() => flip(name)}>
        <i class="dot" style:background={hidden.has(name) ? "transparent" : classColor(name)} style:border-color={classColor(name)}></i>
        <span>{name || "Unclassified"}</span><b style:width="{(n / max) * 56}px" style:background={classColor(name)}></b><small>{n.toLocaleString()}</small></button></li>
    {/each}
  </ul>
  {#if style}
    <div class="seg" role="group" aria-label="Draw {what} as">
      <button aria-pressed={!fill} onclick={() => fill && act("view.fill-detections")}>Outline</button>
      <button aria-pressed={fill} onclick={() => !fill && act("view.fill-detections")}>Fill</button>
    </div>
  {/if}
{/if}
