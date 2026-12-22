<script>
  import { m, TOOLS } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  let { labels = false, skipMove = false } = $props();
</script>
<div class={["tools", { labels }]} role="group" aria-label="Drawing tools">
  {#each TOOLS.filter((t) => !skipMove || t.id !== "move") as t}
    <button aria-pressed={m.tool === t.id} aria-label={t.name} title="{t.name} ({t.key})" onclick={() => { m.tool = m.tool === t.id ? "move" : t.id; if (m.phone) m.sheet = null; }}><Icon name={t.icon} />{#if labels}<span>{t.name}</span>{/if}</button>
  {/each}
</div>
