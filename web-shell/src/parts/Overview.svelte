<script>
  // The whole slide, with a box where you are. Click or drag to move there.
  // Of two slides being compared it is the one last pressed.
  import { viewer } from "../lib/viewer.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { thumbnail } from "../lib/api.js";
  import { act } from "../lib/shell.svelte.js";
  let { width = 140, stage } = $props();
  const beside = $derived((viewer.page?.panes?.length ?? 0) > 0 && viewer.page?.active?.slide ? viewer.page.active : null);
  const s = $derived(beside ?? viewer.page?.slide);
  const id = $derived(beside?.slide ?? route.slide);
  const size = $derived(s?.size ?? [1, 1]);
  const k = $derived(Math.min(width / size[0], (width * 0.8) / size[1]));
  const view = $derived(beside ? beside.view : viewer.page?.place?.view);
  // The slide's part of the canvas: all of it, unless a scan is beside it.
  const part = $derived(beside ? beside.part : viewer.page?.parts?.slide);
  // Shown once the slide's thumbnail has loaded; some slides have none.
  let loaded = $state(false);
  $effect(() => { id; loaded = false; });
  const box = $derived.by(() => {
    if (!view || !stage) return null;
    const [cx, cy, z] = view;
    const w = (part ? part[2] - part[0] : stage.w) / z, h = (part ? part[3] - part[1] : stage.h) / z;
    const x0 = Math.max(0, cx - w / 2), y0 = Math.max(0, cy - h / 2), x1 = Math.min(size[0], cx + w / 2), y1 = Math.min(size[1], cy + h / 2);
    return { x: x0 * k, y: y0 * k, w: Math.max(5, (x1 - x0) * k), h: Math.max(5, (y1 - y0) * k) };
  });
  // Only a drag that began here: one that comes over the map from the slide,
  // such as a shape being drawn, is the slide's until it ends.
  let mine = null;
  function go(e) {
    if (e.type === "pointerdown") e.currentTarget.setPointerCapture(mine = e.pointerId);
    else if (e.pointerId !== mine || !e.buttons) return;
    const r = e.currentTarget.getBoundingClientRect();
    const to = [((e.clientX - r.left) / r.width) * size[0], ((e.clientY - r.top) / r.height) * size[1]];
    if (beside) act("compare.view", { pane: beside.pane, center_px: to });
    else act("view.set", { center: to });
  }
</script>
{#if s?.size && id}
  <button class="overview" hidden={!loaded} aria-label="Overview of {beside?.name ? `the whole of ${beside.name}` : "the whole slide"}. Click to move there." style:width="{size[0] * k}px" style:height="{size[1] * k}px" onpointerdown={go} onpointermove={go} onpointerup={() => (mine = null)} onpointercancel={() => (mine = null)}>
    <img src={route.project && thumbnail(route.project, id)} alt="" draggable="false" onload={() => (loaded = true)} />{#if box}<i style:left="{box.x}px" style:top="{box.y}px" style:width="{box.w}px" style:height="{box.h}px"></i>{/if}
  </button>
{/if}
