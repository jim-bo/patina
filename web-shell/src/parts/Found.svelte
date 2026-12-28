<script>
  // How the cells on the slide were found, and with what settings: the same
  // record as the desktop app's About this layer.
  import { run } from "../lib/viewer.svelte.js";
  import { keys } from "../lib/shell.svelte.js";
  let layers = $state([]);
  $effect(() => {
    keys.cells;
    let gone = false;
    run("layers.list")
      .then((r) => gone || (layers = (r.layers ?? []).filter((l) => l.kind === "detections" && l.method)))
      .catch(() => gone || (layers = []));
    return () => (gone = true);
  });
</script>
{#if layers.length}
  <details class="fold-sec">
    <summary>How the cells were found</summary>
    {#each layers as l (l.id)}
      <p class="facts"><strong>{l.title}</strong>, {l.count.toLocaleString()} cells. {l.description ?? ""}</p>
      <p class="facts">{l.method}</p>
      {#if l.citation}<p class="facts">{l.citation}</p>{/if}
    {/each}
  </details>
{/if}
