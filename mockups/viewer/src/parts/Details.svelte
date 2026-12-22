<script>
  // What is selected: name, class, size, the cells inside, delete.
  import { m, selected, CLASSES, area, cellsIn, TYPES, remove, edit } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  let { close = false } = $props();
  const a = $derived(selected()), c = $derived(a && cellsIn(a));
  const top = $derived(c ? TYPES.map((t, i) => ({ ...t, n: c.by[i] })).filter((t) => t.n).sort((p, q) => q.n - p.n).slice(0, 4) : []);
</script>
{#if a}
  <div class="details">
    <div class="line"><input class="name" aria-label="Name" value={a.name} onchange={(e) => { const v = e.target.value.trim(); if (v) edit("rename", () => (a.name = v)); }} /></div>
    <div class="line"><p class="facts">{area(a) || "Point"} · {a.by}</p>
      <button class="icon" aria-label="Delete {a.name}" title="Delete" onclick={() => remove(a.id)}><Icon name="trash" /></button>
      {#if close}<button class="icon" aria-label="Close" onclick={() => (m.selected = null)}><Icon name="close" /></button>{/if}</div>
    <div class="chips" role="group" aria-label="Class">{#each CLASSES as k}<button aria-pressed={a.cls === k.name} onclick={() => edit("change class", () => (a.cls = k.name))}><i class="dot" style:background={k.color}></i>{k.name}</button>{/each}</div>
    {#if c}<p class="big">{c.exact ? "" : "about "}{c.n.toLocaleString()} <small>cells inside</small></p>
      <ul class="bars">{#each top as t}<li><span>{t.name}</span><i><b style:width="{(t.n / c.n) * 100}%" style:background={t.color}></b></i><small>{Math.round((t.n / c.n) * 100)}%</small></li>{/each}</ul>{/if}
  </div>
{/if}
