<script>
  // The slide's annotations: click to select one and go to it.
  import { act, ui, selectedIds, pick, featureName, featureClass, classColor, area } from "../lib/shell.svelte.js";
  import { isOn, viewer } from "../lib/viewer.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import Labels from "./Labels.svelte";
  let { done = () => {} } = $props();
  const sel = $derived(selectedIds());
  // Slide QC has outlined the tissue here, so the rest can be hidden.
  const checked = $derived(ui.features.some((f) => f.properties?.qc && featureClass(f) === "Tissue"));
</script>
<Labels />
{#if checked}
  <label class="check" title="On screen only: the slide keeps every pixel. Pale tissue such as fat can be hidden too."><input type="checkbox" checked={isOn("view.qc-blackout")} onchange={(e) => act("view.qc-blackout", { on: e.currentTarget.checked })} /> Black out the background</label>
  {#if isOn("view.qc-blackout")}<label class="check"><input type="checkbox" checked={isOn("view.qc-blackout-flagged")} onchange={(e) => act("view.qc-blackout-flagged", { on: e.currentTarget.checked })} /> Black out flagged areas too</label>{/if}
{/if}
{#if ui.features.length}
  <ul class="anns" aria-label="Annotations">
    {#each ui.features as f (f.id)}
      <li><button aria-pressed={sel.has(f.id)} onclick={(e) => { pick(f, { add: e.shiftKey || e.metaKey || e.ctrlKey }); done(); }}>
        <i class="dot" style:background={classColor(featureClass(f))}></i><span>{featureName(f)}</span><small>{area(f)}</small></button></li>
    {/each}
  </ul>
{:else if viewer.page?.slide?.annotations_unread}<p class="empty">This slide's annotations could not be loaded. Open it again to retry.</p>
{:else if viewOnly()}<p class="empty">No annotations on this slide.</p>
{:else}<p class="empty">Nothing drawn yet. Pick a shape in Annotate and drag on the slide.</p>{/if}
