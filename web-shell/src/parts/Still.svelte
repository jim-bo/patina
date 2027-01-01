<script>
  // A still picture of the image that was asked for, shown at once while the
  // viewer (some megabytes) is still on its way. A slide's lies just where
  // the viewer will draw it: its small picture first, then a few of its own
  // tiles, which the viewer takes from the browser's cache afterwards. A
  // scan's is its card's picture, only where that shows the slice asked for.
  // It can't be moved, and the page says that it is a preview.
  import { route } from "../lib/router.svelte.js";
  import { api, thumbnail } from "../lib/api.js";
  import { siteScan } from "../lib/images.svelte.js";
  import { publicSite } from "../lib/session.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import { placeOf, startView, tilesAt } from "../lib/still.js";
  /// `shown` says whether there is a picture up.
  let { stage, pad, shown = $bindable(false) } = $props();

  let info = $state.raw(null), scan = $state(null), up = $state(false);
  const slide = $derived(route.slide && route.project && !route.scan ? `/projects/${encodeURIComponent(route.project)}/slides/${encodeURIComponent(route.slide)}` : null);
  const small = $derived(slide && thumbnail(route.project, route.slide));
  $effect(() => {
    const at = slide;
    info = null;
    up = false;
    if (at) api(`${at}/info`).then((i) => { if (at === slide && i?.levels?.length) info = i; }).catch(() => {});
  });
  $effect(() => {
    const key = !route.slide && route.slice == null ? route.scan : null;
    scan = null;
    if (key) siteScan(key).then((s) => { if (key === route.scan) scan = s?.picture ?? null; }).catch(() => {});
  });
  $effect(() => void (shown = up));

  const size = $derived(info && [info.levels[0].width, info.levels[0].height]);
  const view = $derived(size && stage.w && startView(size, stage, pad, route.view));
  const place = $derived(view && placeOf(size, stage, view));
  // Where the slide's tiles are: a public site serves them by image.
  const uri = $derived(ui.slides.find((s) => s.key === String(route.slide))?.uri);
  const base = $derived(uri?.startsWith("/api/v1/images/") ? uri : publicSite() ? null : `/api/v1${slide}`);
  // A multiplex slide's need the viewer to give them colours.
  const tiles = $derived(view && base && info.channels === "Rgb" ? tilesAt(info, stage, view) : []);
  const px = (p) => `left:${p.left}px;top:${p.top}px;width:${p.width}px;height:${p.height}px`;
</script>

<div class="still" aria-hidden="true">
  {#if place}
    <img src={small} alt="" style={px(place)} onload={() => (up = true)} onerror={(e) => (e.currentTarget.hidden = true)} />
    {#each tiles as t (`${base}/${t.level}/${t.col}/${t.row}`)}
      <img src={`${base}/tiles/${t.level}/${t.col}/${t.row}`} alt="" style={px(t)} onload={() => (up = true)} onerror={(e) => (e.currentTarget.hidden = true)} />
    {/each}
  {:else if scan}
    <img class="scan" src={scan} alt="" style={`left:${pad.left}px;top:${pad.top}px;width:${stage.w - pad.left - pad.right}px;height:${stage.h - pad.top - pad.bottom}px`} onload={() => (up = true)} />
  {/if}
</div>

<style>
  .still { position: absolute; inset: 0; overflow: hidden; pointer-events: none; }
  img { position: absolute; max-width: none; }
  .scan { object-fit: contain; }
</style>
