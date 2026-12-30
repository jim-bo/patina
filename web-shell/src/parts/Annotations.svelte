<script>
  // The slide's annotations: click to select one and go to it. What slide QC
  // outlined is apart from them, in SlideQc.
  import { ui, drawn, selectedIds, pick, act, featureName, isLocked, size } from "../lib/shell.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { isNew } from "../lib/news.svelte.js";
  import { shapeColor } from "../lib/people.svelte.js";
  import People from "./People.svelte";
  import Icon from "./Icon.svelte";
  import Labels from "./Labels.svelte";
  let { done = () => {} } = $props();
  // The annotations as a GeoJSON file, which QuPath reads.
  function save() {
    const name = ui.slides.find((s) => s.key === String(route.slide))?.name ?? "slide";
    const url = URL.createObjectURL(new Blob([JSON.stringify({ type: "FeatureCollection", features: drawn() })], { type: "application/geo+json" }));
    Object.assign(document.createElement("a"), { href: url, download: `${name}.geojson` }).click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  const sel = $derived(selectedIds());
</script>
<Labels />
<People {done} />
{#if drawn().length}
  <ul class="anns" aria-label="Annotations">
    {#each drawn() as f (f.id)}
      <li class={{ line: isLocked(f) }}><button aria-pressed={sel.has(f.id)} onclick={(e) => { pick(f, { add: e.shiftKey || e.metaKey || e.ctrlKey }); done(); }}>
        <i class="dot" style:background={shapeColor(f)}></i><span>{featureName(f)}</span>{#if isNew(f.properties?.patina?.created, f.properties?.patina?.author)}<small class="new">New</small>{/if}<small>{size(f)}</small></button>{#if isLocked(f)}{#if viewOnly()}<span class="shutlock" role="img" aria-label="Locked"><Icon name="lock" size={15} /></span>{:else}<button class="icon" aria-label="Unlock {featureName(f)}" title="Locked: it can't be moved, changed or deleted. Press to unlock" onclick={() => act("objects.unlock", { ids: [f.id] })}><Icon name="lock" size={15} /></button>{/if}{/if}</li>
    {/each}
  </ul>
  <button class="add" onclick={save}>Save as GeoJSON</button>
{:else if viewer.page?.slide?.annotations_unread}<p class="empty">This slide's annotations could not be loaded. Open it again to retry.</p>
{:else if viewOnly()}<p class="empty">No annotations on this slide.</p>
{:else}<p class="empty">Nothing drawn yet. Pick a shape in Annotate and drag on the slide.</p>{/if}
