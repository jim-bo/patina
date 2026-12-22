<script>
  import { m, list, select, classColor, area } from "../lib/state.svelte.js";
</script>
{#if list().length}
  <ul class="anns">{#each list() as a (a.id)}<li><button aria-pressed={m.selected === a.id} onclick={() => { select(a.id); if (m.phone && m.layout !== "task") m.sheet = null; }}><i class="dot" style:background={classColor(a.cls)}></i><span>{a.name}</span><small>{area(a)}</small></button></li>{/each}</ul>
{:else}<p class="empty">Nothing drawn yet. Pick a shape and drag on the slide.</p>{/if}
