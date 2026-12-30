<script>
  // The project's images, scans and slides alike, by patient: a strip along
  // the bottom, or a list.
  import { route } from "../lib/router.svelte.js";
  import { ui, act, tasks } from "../lib/shell.svelte.js";
  import { images, nameOf, SLIDE } from "../lib/images.svelte.js";
  import { open } from "../lib/flip.svelte.js";
  import { newFrom, newWords } from "../lib/news.svelte.js";
  import { tagWords } from "../lib/phi.js";
  import PhiChip from "./PhiChip.svelte";
  import Picture from "./Picture.svelte";
  let { strip = false, compare = false, done = () => {} } = $props();
  const isNow = (i) => i.key === (i.kind === "scan" ? route.scan : route.slide);
  // One heading per patient, where there are scans to tell apart.
  const named = $derived(images.scans.length > 0 && images.patients.length > 1);

  // The strip scrolls, so keep what is open in view: when another image
  // opens, the list arrives or the strip changes width. What is already in
  // view stays put.
  let list = $state(null);
  let width = $state(0);
  $effect(() => {
    if (!strip || !list || !width) return;
    void [route.slide, route.scan, images.patients];
    const item = list.querySelector("li.now");
    if (!item) return;
    const s = list.getBoundingClientRect(), r = item.getBoundingClientRect();
    if (r.left >= s.left && r.right <= s.right) return;
    // In the middle, so the ones beside it show there is more either way.
    list.scrollLeft += r.left - s.left - Math.max(0, (s.width - r.width) / 2);
  });
</script>
{#snippet item(i)}
  <li class={{ now: isNow(i) }} draggable={i.kind === "slide"} ondragstart={(e) => e.dataTransfer.setData(SLIDE, i.key)}>
    <button aria-current={isNow(i) ? "true" : undefined} title={nameOf(i)} onclick={() => { open(i); done(); }}>
      <Picture image={i} /><span><strong>{nameOf(i)}</strong>{#if i.phi && !strip}<small><PhiChip standing={i.phi} /></small>{/if}{#if i.kind === "scan"}<small>{[i.label === i.name ? null : i.label, i.detail].filter(Boolean).join(" · ")}</small>{:else if i.label !== "Slide" || i.tags?.length}<small>{i.label === "Slide" ? i.tags.map(tagWords).join(", ") : i.label}</small>{/if}{#if i.kind === "slide" && !isNow(i) && newFrom(route.project, i.id).length}<small class="new">{newWords(newFrom(route.project, i.id))}</small>{/if}</span></button>
    {#if compare && tasks().some(([id]) => id === "compare") && i.kind === "slide" && i.key !== route.slide && route.slide && !route.scan}<button class="quiet" onclick={() => { act("compare.open", { slide: i.id }); ui.task = "compare"; done(); }}>Compare</button>{/if}
  </li>
{/snippet}
<ul class={strip ? "strip" : "slides"} bind:this={list} bind:clientWidth={width}>
  {#each images.patients as p (p.key)}
    {#if named && !strip}<li class="who">{p.name ?? "Other images"}</li>{/if}
    {#each [...p.scans, ...p.slides] as i (i.kind + i.key)}{@render item(i)}{/each}
  {/each}
</ul>
