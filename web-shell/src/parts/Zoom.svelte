<script>
  // Zoom, with the magnification when the slide knows its pixel size.
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  const z = $derived(viewer.page?.place?.view?.[2]);
  const mpp = $derived(viewer.page?.slide?.mpp);
  // As a microscope objective: a 0.25 µm/px scan shown 1:1 is 40×.
  const mag = $derived(z && mpp ? (10 * z) / mpp : null);
  const label = $derived(mag ? `${mag.toFixed(mag < 9.5 ? 1 : 0)}×` : z ? `${Math.round(z * 100)}%` : "");
</script>
<div class="zoom" role="group" aria-label="Zoom">
  <button aria-label="Zoom out" title="Zoom out (−)" onclick={() => act("view.zoom-out")}><Icon name="minus" /></button>
  <span title={mag ? "Magnification" : "Zoom"}>{label}</span>
  <button aria-label="Zoom in" title="Zoom in (+)" onclick={() => act("view.zoom-in")}><Icon name="plus" /></button>
  <button aria-label="Fit the whole slide" title="Fit the whole slide (0)" onclick={() => act("view.fit")}><Icon name="fit" /></button>
</div>
