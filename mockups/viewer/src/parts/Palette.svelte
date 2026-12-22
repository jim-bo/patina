<script>
  // One searchable list in place of eight menus.
  import { m, commands } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  let q = $state(""), at = $state(0), box, opener;
  const all = commands();
  const hits = $derived(all.filter((c) => (c.group + " " + c.name).toLowerCase().includes(q.trim().toLowerCase())));
  $effect(() => { opener = document.activeElement; box.focus(); return () => opener?.focus?.({ preventScroll: true }); });
  $effect(() => { q; at = 0; });
  function run(c) { m.palette = false; c.run(); }
  function key(e) {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); at = (at + (e.key === "ArrowDown" ? 1 : -1) + hits.length) % Math.max(1, hits.length); requestAnimationFrame(() => document.querySelector(".palette [aria-selected=true]")?.scrollIntoView({ block: "nearest" })); }
    else if (e.key === "Enter" && hits[at]) run(hits[at]);
  }
</script>
<div class="veil" role="presentation" onclick={(e) => e.target === e.currentTarget && (m.palette = false)}>
  <div class="palette" role="dialog" aria-label="Find a command">
    <label><Icon name="search" /><input id="palette-search" bind:this={box} bind:value={q} onkeydown={key} placeholder="Search for anything you can do" autocomplete="off" /><button class="icon" aria-label="Close" onclick={() => (m.palette = false)}><Icon name="close" /></button></label>
    <ul role="listbox" aria-label="Commands">
      {#each hits as c, i}
        {#if !i || hits[i - 1].group !== c.group}<li class="group" role="presentation">{c.group}</li>{/if}
        <li role="option" aria-selected={i === at}><button tabindex="-1" onclick={() => run(c)}><span>{c.name}</span>{#if c.key}<kbd>{c.key}</kbd>{/if}</button></li>
      {:else}<li class="empty">Nothing matches "{q}".</li>{/each}
    </ul>
  </div>
</div>
