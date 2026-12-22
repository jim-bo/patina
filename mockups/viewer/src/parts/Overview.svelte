<script>
  // The whole slide, with a box where you are. Click or drag to move there.
  import { m, slide, paneW, DATA, stopGlide } from "../lib/state.svelte.js";
  let { width = 150 } = $props();
  const s = $derived(slide()), k = $derived(Math.min(width / s.w, (width * 1.05) / s.h));
  const box = $derived.by(() => { const w = paneW() / m.view.z, h = m.stage.h / m.view.z, x0 = Math.max(0, m.view.x - w / 2), y0 = Math.max(0, m.view.y - h / 2), x1 = Math.min(s.w, m.view.x + w / 2), y1 = Math.min(s.h, m.view.y + h / 2);
    return { x: x0 * k, y: y0 * k, w: Math.max(5, (x1 - x0) * k), h: Math.max(5, (y1 - y0) * k) }; });
  function go(e) { if (e.type === "pointermove" && !e.buttons) return; stopGlide(); const r = e.currentTarget.getBoundingClientRect(); m.view = { ...m.view, x: ((e.clientX - r.left) / r.width) * s.w, y: ((e.clientY - r.top) / r.height) * s.h }; }
</script>
<button class="overview" aria-label="Overview of the whole slide. Click to move there." style:width="{s.w * k}px" style:height="{s.h * k}px" onpointerdown={go} onpointermove={go}>
  <img src={DATA + s.thumb} alt="" draggable="false" /><i style:left="{box.x}px" style:top="{box.y}px" style:width="{box.w}px" style:height="{box.h}px"></i>
</button>
