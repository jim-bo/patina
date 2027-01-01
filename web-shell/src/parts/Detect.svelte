<script>
  // Find cells: run a cell detector on the selected area, the part of the
  // slide in view, or the whole slide, and follow its progress. On a public
  // site it is an area that the person drew, of a size and as often as the
  // site allows, or the whole slide once they have seen what it takes.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, areaText, keys, selectedFeature, ui } from "../lib/shell.svelte.js";
  import { api } from "../lib/api.js";
  import { publicSite } from "../lib/session.svelte.js";
  import { askDetection, detectionTerms, finding, follow, running, stopping } from "../lib/detection.svelte.js";
  // `stage` is the size of the canvas, `cover` how much of it the cards hide
  // from each side.
  let { stage, cover } = $props();
  let detectors = $state([]);
  let detector = $state("");
  let anywhere = $state(true);
  // Which colours to measure in the cells: asked when the slide doesn't say,
  // because an IHC slide read as H&E gives numbers for a stain it hasn't.
  let known = $state(undefined);
  let stain = $state("");
  const asksStain = $derived.by(() => {
    const some = detector ? detectors.filter((d) => d.id === detector) : detectors;
    return known === null && some.some((d) => d.params?.properties?.stain);
  });
  // Why this detector may do badly on the slide: it is too coarse, or has a
  // stain the detector wasn't trained on.
  let suits = $state("");
  const cautions = $derived(detectors.find((d) => d.id === (detector || suits))?.cautions ?? []);
  $effect(() => {
    const said = known === null && stain ? { stain } : {};
    viewer.status === "ready" &&
      run("analysis.detectors", said)
        .then((r) => {
          detectors = [...(r.detectors ?? []), ...(r.server_detectors ?? [])].filter((d) => d.available === true || d.available === undefined);
          known = r.stain;
          suits = r.default ?? "";
          anywhere = detectors.length > 0 || !!r.server_detectors;
        })
        .catch(() => (detectors = []));
  });
  // Cells with types are on the slide: go on with the detector that gave them,
  // because another would replace them with cells that have none.
  let chose = false;
  $effect(() => {
    keys.cells;
    if (!detectors.length) return;
    run("layers.list")
      .then((r) => {
        const typed = (r.layers ?? []).find((l) => l.id === "detections" && l.check);
        if (!chose && !detector && detectors.some((d) => d.id === typed?.detector)) detector = typed.detector;
      })
      .catch(() => {});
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
  // The whole slide, on a site that does those. How much tissue there is and
  // how long it takes comes first: it is one of few, and replaces every cell.
  const whole = $derived(terms?.whole_slide ?? null);
  const usedUp = $derived(whole?.runs_left === 0);
  let look = $state(null);
  async function askWhole() {
    const { project, slide } = viewer.page.place;
    const mine = (look = { asking: true, slide });
    const answer = await api(`/projects/${project}/slides/${slide}/analysis/estimate`, { method: "POST", body: detector ? { detector } : {} })
      .catch((e) => ({ error: e.message }));
    if (look?.slide === mine.slide) look = { ...answer, slide, detector };
  }
  // Not for another slide or detector than it was asked for.
  $effect(() => {
    if (look && !look.asking && (look.slide !== viewer.page?.place?.slide || look.detector !== detector)) look = null;
  });
  const tissue = $derived(look?.tissue_mm2 ? `About ${Math.max(1, Math.round(look.tissue_mm2)).toLocaleString()} mm² of tissue, which takes about ${look.minutes} minutes.` : "");
  function draw() {
    act("tools.rectangle");
    if (ui.phone) ui.sheet = false;
  }
  const area = $derived(selectedFeature()?.geometry?.type?.includes("Polygon") ? selectedFeature() : null);
  // Why no run can start now.
  const wait = $derived(stopping() ? "The last run is still stopping" : running() ? "Cells are being found now. Wait, or stop that run first" : asksStain && !stain ? "Choose the stain first" : undefined);
  /// The part of the slide that no card hides, [x, y, width, height] in its
  /// pixels.
  function inSight() {
    const [cx, cy, z] = viewer.page.place.view;
    // Beside a scan the slide has only a part of the canvas.
    const [l, t, r, b] = viewer.page.parts?.slide ?? [0, 0, stage.w, stage.h];
    const [left, right] = [Math.max(l, cover.left), Math.min(r, stage.w - cover.right)];
    const [top, bottom] = [Math.max(t, cover.top), Math.min(b, stage.h - cover.bottom)];
    return [cx + (left - (l + r) / 2) / z, cy + (top - (t + b) / 2) / z, Math.max(1, right - left) / z, Math.max(1, bottom - top) / z];
  }
  async function start(where) {
    const args = detector ? { detector } : {};
    if (asksStain) args.params = { stain };
    if (where === "area") args.annotation = area.id;
    else if (where === "slide") args.whole_slide = true;
    else args.rect = inSight();
    const r = await act("analysis.detect", args);
    look = null;
    if (r !== undefined) {
      finding.status = r;
      follow();
    }
    askDetection();
  }
  // Asked for from the panel of an outline.
  let form = $state(null);
  $effect(() => {
    if (!finding.wanted || !form) return;
    finding.wanted = false;
    // Once the parts above it have their size.
    const later = () => form?.scrollIntoView({ block: "center" });
    later();
    setTimeout(later, 400);
  });
</script>
<div class="form" bind:this={form}>
  {#if !anywhere}
    <p class="facts">No cell detector can run here yet.</p>
  {:else if detectors.length > 1}
    <label>Detector
      <select bind:value={detector} onchange={() => (chose = true)}><option value="">The one that suits the slide</option>{#each detectors as d (d.id)}<option value={d.id}>{d.label ?? d.id}</option>{/each}</select>
    </label>
    {@const about = detectors.find((d) => d.id === detector)?.about}
    {#if about}<p class="facts">{about}</p>{/if}
  {/if}
  {#if asksStain}
    <label>Stain
      <select bind:value={stain}><option value="">Choose…</option><option value="H&amp;E">H&amp;E</option><option value="H-DAB">IHC: haematoxylin and DAB</option></select>
    </label>
  {/if}
  {#each cautions as c (c)}<p class="facts caution" role="note">{c}</p>{/each}
  {#if !publicSite()}
    <div class="line wrap">
      {#if area}<button class="solid" disabled={!!wait} title={wait} onclick={() => start("area")}>In the selected area</button>{/if}
      <button class={area ? "quiet" : "solid"} disabled={!!wait} title={wait} onclick={() => start("view")}>In view</button>
      <button class="quiet" disabled={!!wait} title={wait} onclick={() => start("slide")}>Whole slide</button>
    </div>
    {#if wait}<p class="facts">{wait}.</p>{/if}
    <p class="facts">In view leaves out what the panels cover{ui.map && !ui.phone ? ", but not what is under the overview map" : ""}.</p>
  {:else}
    {#if area}
      <div class="line wrap"><button class="solid" disabled={!!refused || !!wait} title={wait} onclick={() => start("area")}>Find cells in the selected area</button></div>
      {#if refused ?? wait}<p class="facts">{refused ?? `${wait}.`}</p>{/if}
    {:else}
      <p class="facts">Draw around the part you want, or select an area you drew.</p>
      <div class="line wrap"><button class="solid" onclick={draw}>Draw an area</button></div>
    {/if}
    {#if terms?.runs_left != null && !(refused && terms.runs_left === 0)}
      <p class="facts">{terms.max_area_mm2 ? `Up to ${terms.max_area_mm2} mm² at a time. ` : ""}{terms.runs_left === 1 ? "1 run" : `${terms.runs_left} runs`} left today.</p>
    {/if}
    {#if whole && !running()}
      {#if !look || look.asking}
        <div class="line wrap"><button class="quiet" disabled={usedUp || !viewer.page?.place?.slide || look?.asking} onclick={askWhole}>{look?.asking ? "Looking for the tissue…" : "Whole slide…"}</button></div>
      {:else if look.error}
        <p class="facts">{look.error}</p>
      {:else}
        <p class="facts">{tissue} You can close the page meanwhile. It finds the nuclei, and they replace the cells this slide has now.</p>
        <div class="line wrap">
          <button class="solid" onclick={() => start("slide")}>Find cells in the whole slide</button>
          <button class="quiet" onclick={() => (look = null)}>Cancel</button>
        </div>
      {/if}
      {#if whole.runs_left != null}
        <p class="facts">{usedUp ? "No whole slide is left today. There are more after midnight UTC." : `${whole.runs_left === 1 ? "1 whole slide" : `${whole.runs_left} whole slides`} left today.`}</p>
      {/if}
    {/if}
  {/if}
  {#if !running() && finding.status?.error}
    <p class="facts">{finding.status.error}</p>
  {/if}
</div>
