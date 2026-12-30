<script>
  // How the cells on the slide were found and classified, and with what settings: the same
  // record as the desktop app's About this layer.
  import { run, viewer } from "../lib/viewer.svelte.js";
  import { cellsWord, keys } from "../lib/shell.svelte.js";
  let layers = $state([]);
  $effect(() => {
    keys.cells;
    let gone = false;
    run("layers.list")
      .then((r) => gone || (layers = (r.layers ?? []).filter((l) => l.kind === "detections" && (l.method || l.classified_by))))
      .catch(() => gone || (layers = []));
    return () => (gone = true);
  });
</script>
{#if viewer.page?.slide?.searched_edge}<p class="facts">Cells were looked for only inside the dashed line.</p>{/if}
{#if layers.length}
  <!-- Types that a model gave: said beside their counts, not only in the fold below. -->
  {#each layers.filter((l) => l.id === "detections" && l.check) as l (l.id)}<p class="facts">{l.check}</p>{/each}
  <!-- What the runs behind them were warned of: it holds for every count of these cells. -->
  {#each [...new Set(layers.flatMap((l) => l.cautions ?? []))] as c (c)}<p class="facts caution" role="note">{c}</p>{/each}
  <details class="fold-sec">
    <summary>How the {cellsWord()} were found</summary>
    {#each layers as l (l.id)}
      <p class="facts"><strong>{l.title}</strong>, {l.count.toLocaleString()} {cellsWord(l.count)}. {l.description ?? ""}</p>
      {#each l.method?.split("\n") ?? [] as line, i (i)}<p class="facts">{line}</p>{/each}
      {#each l.classified_by?.split("\n") ?? [] as line (line)}<p class="facts">Classified by {line}</p>{/each}
      {#if l.citation}<p class="facts">{l.citation}</p>{/if}
    {/each}
  </details>
{/if}
