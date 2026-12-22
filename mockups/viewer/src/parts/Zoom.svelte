<script>
  import { m, zoomBy, fit, slide } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  const mag = $derived((10 * m.view.z) / slide().um);
</script>
<div class="zoom" role="group" aria-label="Zoom">
  <button aria-label="Zoom out" title="Zoom out (−)" onclick={() => zoomBy(1 / 1.6)}><Icon name="minus" /></button>
  <span title="Magnification">{mag.toFixed(mag < 9.5 ? 1 : 0)}×</span>
  <button aria-label="Zoom in" title="Zoom in (+)" onclick={() => zoomBy(1.6)}><Icon name="plus" /></button>
  <button aria-label="Fit the whole slide" title="Fit the whole slide (0)" onclick={fit}><Icon name="fit" /></button>
</div>
