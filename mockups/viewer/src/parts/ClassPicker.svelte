<script>
  // The class the next shape gets.
  import { m, CLASSES, classColor } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  let { up = false } = $props();
  let open = $state(false);
</script>
<div class="pick" onfocusout={(e) => { if (!e.currentTarget.contains(e.relatedTarget)) open = false; }}>
  <button aria-expanded={open} title="Class for new shapes" onclick={() => (open = !open)}><i class="dot" style:background={classColor(m.cls)}></i><span>{m.cls}</span><Icon name={up ? "up" : "down"} size={14} /></button>
  {#if open}<ul class={["menu", { up }]}>
    {#each CLASSES as c}<li><button aria-pressed={m.cls === c.name} onclick={() => { m.cls = c.name; open = false; }}><i class="dot" style:background={c.color}></i>{c.name}</button></li>{/each}
  </ul>{/if}
</div>
