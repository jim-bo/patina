<script>
  // Zoom, the same for both kinds of image: a slide's as a magnification
  // when it knows its pixel size; a scan's as times the fitted size, with
  // the slice on screen. Of two slides being compared it is the one last
  // pressed, which the buttons act on.
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  let { kind = "slide" } = $props();
  const scan = $derived(viewer.page?.series);
  const z = $derived((viewer.page?.active?.view ?? viewer.page?.place?.view)?.[2]);
  const mpp = $derived((viewer.page?.active ?? viewer.page?.slide)?.mpp);
  // As a microscope objective: a 0.25 µm/px scan shown 1:1 is 40×.
  const mag = $derived(z && mpp ? (10 * z) / mpp : null);
  const label = $derived(
    kind === "scan" ? `${Math.round((scan?.zoom ?? 1) * 100)}%` : mag ? `${mag.toFixed(mag < 9.5 ? 1 : 0)}×` : z ? `${Math.round(z * 100)}%` : "",
  );
  const by = (f) => (kind === "scan" ? act("series.zoom", { factor: f }) : act(f > 1 ? "view.zoom-in" : "view.zoom-out"));
  const fit = () => (kind === "scan" ? act("series.zoom", { fit: true }) : act("view.fit"));
</script>
<div class="zoom" role="group" aria-label={kind === "scan" ? "Scan zoom" : "Zoom"}>
  <button aria-label="Zoom out" title="Zoom out (−)" onclick={() => by(1 / 1.5)}><Icon name="minus" /></button>
  <span title={mag && kind === "slide" ? "Magnification" : "Zoom"}>{label}</span>
  <button aria-label="Zoom in" title="Zoom in (+)" onclick={() => by(1.5)}><Icon name="plus" /></button>
  <button aria-label="Fit the whole {kind}" title="Fit the whole {kind} (0)" onclick={fit}><Icon name="fit" /></button>
</div>
