<script>
  // The slide's annotations: click to select one and go to it. What slide QC
  // outlined is apart from them, in SlideQc.
  import { drawn, selectedIds, pick, featureName, featureClass, classColor, area } from "../lib/shell.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import Labels from "./Labels.svelte";
  let { done = () => {} } = $props();
  const sel = $derived(selectedIds());
</script>
<Labels />
{#if drawn().length}
  <ul class="anns" aria-label="Annotations">
    {#each drawn() as f (f.id)}
      <li><button aria-pressed={sel.has(f.id)} onclick={(e) => { pick(f, { add: e.shiftKey || e.metaKey || e.ctrlKey }); done(); }}>
        <i class="dot" style:background={classColor(featureClass(f))}></i><span>{featureName(f)}</span><small>{area(f)}</small></button></li>
    {/each}
  </ul>
{:else if viewer.page?.slide?.annotations_unread}<p class="empty">This slide's annotations could not be loaded. Open it again to retry.</p>
{:else if viewOnly()}<p class="empty">No annotations on this slide.</p>
{:else}<p class="empty">Nothing drawn yet. Pick a shape in Annotate and drag on the slide.</p>{/if}
