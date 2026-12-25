<script>
  // Find cells: run a cell detector on the selected area, the part of the
  // slide in view, or the whole slide, and follow its progress. On a public
  // site it is an area that the person drew, of a size and as often as the
  // site allows.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, areaText, selectedFeature, ui } from "../lib/shell.svelte.js";
  import { publicSite } from "../lib/session.svelte.js";
  import { askDetection, detectionTerms } from "../lib/detection.svelte.js";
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
        })
        .catch(() => (detectors = []));
  });
  const terms = $derived(detectionTerms());
  // Why the selected area can't be used here. The detector reads the whole
  // rectangle around it.
  const refused = $derived.by(() => {
    if (!area || !terms) return null;
    if (terms.runs_left === 0) return "Today's runs are used up. There are more after midnight UTC.";
    const um = viewer.page?.slide?.mpp, most = terms.max_area_mm2;
    if (!um || !most) return null;
    const points = area.geometry.coordinates.flat(area.geometry.type === "Polygon" ? 1 : 2);
    const side = (i) => points.reduce((m, p) => Math.max(m, p[i]), -Infinity) - points.reduce((m, p) => Math.min(m, p[i]), Infinity);
    const size = side(0) * side(1) * um * um;
    return size > most * 1e6 ? `The rectangle around this area is ${areaText(size)}, and at most ${most} mm² fits in a run. Draw a smaller one.` : null;
  });
  function draw() {
    act("tools.rectangle");
    if (ui.phone) ui.sheet = false;
  }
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
    askDetection();
  }
  // One that was started before this card was opened.
  $effect(() => {
    if (viewer.status === "ready") poll();
  });
  const pct = $derived(status?.fraction != null ? Math.round(status.fraction * 100) : null);
  const progress = $derived.by(() => {
    if (status?.state === "queued") return "Waiting for another run on the server to end";
    if (publicSite() && !pct) return "Getting ready, which takes about half a minute";
    return `Finding cells${pct != null ? `: ${pct}%` : "…"}`;
  });
</script>
<div class="form">
  {#if !anywhere}
    <p class="facts">No cell detector can run here yet.</p>
  {:else if detectors.length > 1}
    <label>Detector
      <select bind:value={detector}><option value="">The one that suits the slide</option>{#each detectors as d (d.id)}<option value={d.id}>{d.label ?? d.id}</option>{/each}</select>
    </label>
  {/if}
  {#if !publicSite()}
    <div class="line wrap">
      {#if area}<button class="solid" onclick={() => start("area")}>In the selected area</button>{/if}
      <button class={area ? "quiet" : "solid"} onclick={() => start("view")}>In view</button>
      <button class="quiet" onclick={() => start("slide")}>Whole slide</button>
    </div>
  {:else}
    {#if area}
      <div class="line wrap"><button class="solid" disabled={!!refused || running(status)} onclick={() => start("area")}>Find cells in the selected area</button></div>
      {#if refused}<p class="facts">{refused}</p>{/if}
    {:else}
      <p class="facts">Draw around the part you want, or select an area you drew.</p>
      <div class="line wrap"><button class="solid" onclick={draw}>Draw an area</button></div>
    {/if}
    {#if terms?.runs_left != null && !(refused && terms.runs_left === 0)}
      <p class="facts">{terms.max_area_mm2 ? `Up to ${terms.max_area_mm2} mm² at a time. ` : ""}{terms.runs_left === 1 ? "1 run" : `${terms.runs_left} runs`} left today.</p>
    {/if}
  {/if}
  {#if running(status)}
    <p class="facts">{progress} <button class="quiet" onclick={() => act("analysis.cancel").then(poll)}>Stop</button></p>
  {:else if status?.error}
    <p class="facts">{status.error}</p>
  {/if}
</div>
