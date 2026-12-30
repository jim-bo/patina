<script>
  // On a phone, going through a prediction layer's top tiles: the tray is
  // away, so that the tile can be seen, and the next one is a tap away here.
  import { act, stepped, ui } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  const at = $derived(stepped());
  const what = $derived(at?.kind === "points" ? "point" : "tile");
  const of = $derived(at?.shown ?? at?.count ?? 0);
  const go = (by) => act("predictions.top", { id: at.id, index: at.top_index + by });
</script>

{#if at?.top_index != null}
  <div class="float toptiles" role="group" aria-label="Top {what}s of {at.name}">
    <button class="icon" aria-label="Previous top {what}" disabled={at.top_index < 1} onclick={() => go(-1)}><Icon name="left" /></button>
    <span role="status"><small>{at.name}</small>Top {what} {at.top_index + 1} of {of.toLocaleString()}</span>
    <button class="icon" aria-label="Next top {what}" disabled={at.top_index + 1 >= of} onclick={() => go(1)}><Icon name="right" /></button>
    <button class="icon" aria-label="Stop going through the top {what}s" onclick={() => (ui.stepping = null)}><Icon name="close" /></button>
  </div>
{/if}
