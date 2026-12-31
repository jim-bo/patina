<script>
  // On a phone, the annotation that stays selected with its details put away,
  // so that it can be seen and dragged: they are a tap away here.
  import { act, annotationColor, featureClass, featureName, selectedFeature, size, ui } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  const f = $derived(selectedFeature());
</script>

{#if f}
  <div class="float toptiles" role="group" aria-label="Selected">
    <button class="open" aria-label="Details of {featureName(f)}" onclick={() => (ui.away = null)}><i class="dot" style:background={annotationColor(featureClass(f))}></i><span>{featureName(f)}</span><small>{size(f)}</small><Icon name="up" size={16} /></button>
    <button class="icon" aria-label="Deselect {featureName(f)}" onclick={() => act("objects.select", { ids: [] })}><Icon name="close" /></button>
  </div>
{/if}
