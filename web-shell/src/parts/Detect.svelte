<script>
  // Find cells: run a cell detector on the selected area, the part of the
  // slide in view, or the whole slide, and follow its progress.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, selectedFeature } from "../lib/shell.svelte.js";
  let { stage } = $props();
  let detectors = $state([]);
  let detector = $state("");
  let status = $state(null);
  let anywhere = $state(true);
  $effect(() => {
    viewer.status === "ready" &&
      run("analysis.detectors")
        .then((r) => {
          detectors = [...(r.detectors ?? []), ...(r.server_detectors ?? [])].filter((d) => d.available === true || d.available === undefined);
          anywhere = detectors.length > 0 || !!r.server_detectors;
          detector ||= detectors[0]?.id ?? "";
        })
        .catch(() => (detectors = []));
  });
  const area = $derived(selectedFeature()?.geometry?.type?.includes("Polygon") ? selectedFeature() : null);
  // A server starts one run at a time: a new one may wait its turn first.
  const running = (s) => ["queued", "running", "cancelling"].includes(s?.state);
  let timer = null;
  function poll() {
    clearTimeout(timer);
    run("analysis.status")
      .then((s) => {
        status = s;
        if (running(s)) timer = setTimeout(poll, 700);
      })
      .catch(() => (status = null));
  }
  $effect(() => () => clearTimeout(timer));
  async function start(where) {
    const args = detector ? { detector } : {};
    if (where === "area") args.annotation = area.id;
    else if (where === "slide") args.whole_slide = true;
    else {
      const [cx, cy, z] = viewer.page.place.view;
      const w = stage.w / z, h = stage.h / z;
      args.rect = [cx - w / 2, cy - h / 2, w, h];
    }
    const r = await act("analysis.detect", args);
    if (r !== undefined) poll();
  }
  const pct = $derived(status?.fraction != null ? Math.round(status.fraction * 100) : null);
</script>
<div class="form">
  {#if !anywhere}
    <p class="facts">No cell detector can run here yet.</p>
  {:else if detectors.length > 1}
    <label>Detector
      <select bind:value={detector}>{#each detectors as d (d.id)}<option value={d.id}>{d.label ?? d.id}</option>{/each}</select>
    </label>
  {/if}
  <div class="line wrap">
    {#if area}<button class="solid" onclick={() => start("area")}>In the selected area</button>{/if}
    <button class={area ? "quiet" : "solid"} onclick={() => start("view")}>In view</button>
    <button class="quiet" onclick={() => start("slide")}>Whole slide</button>
  </div>
  {#if running(status)}
    <p class="facts">{status.state === "queued" ? "Waiting for another run on the server to end" : `Finding cells${pct != null ? `: ${pct}%` : "…"}`} <button class="quiet" onclick={() => act("analysis.cancel").then(poll)}>Stop</button></p>
  {:else if status?.message}
    <p class="facts">{status.message}</p>
  {/if}
</div>
