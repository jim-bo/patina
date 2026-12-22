<script>
  import { viewer, reason } from "../lib/viewer.svelte.js";
  import { ui, act, TOOLS } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  let { labels = false, skipMove = false } = $props();
  const tool = $derived(viewer.page?.slide?.tool);
  function use(t) {
    const id = tool === t.id ? "move" : t.id;
    if (reason(`tools.${id}`)) return;
    act(`tools.${id}`);
    if (ui.phone) ui.sheet = false;
  }
</script>
<div class={["tools", { labels }]} role="group" aria-label="Drawing tools">
  {#each TOOLS.filter((t) => !skipMove || t.id !== "move") as t}
    <button aria-pressed={tool === t.id} aria-label={t.name} disabled={!!reason(`tools.${t.id}`)} title={reason(`tools.${t.id}`) ?? `${t.name} (${t.key})`} onclick={() => use(t)}><Icon name={t.icon} />{#if labels}<span>{t.name}</span>{/if}</button>
  {/each}
</div>
