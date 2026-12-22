<script>
  // Two measurements against each other, one dot per cell (an even sample
  // of up to 6,000). Drag a box to pick the cells inside it: they become
  // the cell selection, which lights up on the slide.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { ui, act, classColor, keys } from "../lib/shell.svelte.js";

  const measurements = $derived(ui.summary?.measurements ?? []);
  let ax = $state([null, null]);
  $effect(() => {
    // Default to the first two markers, else the first two measurements.
    if (ax[0] || measurements.length < 2) return;
    const means = measurements.filter((m) => / mean$/.test(m.name) && !/DAPI|Hoechst/i.test(m.name));
    const pickTwo = (means.length >= 2 ? means : measurements).slice(0, 2).map((m) => m.name);
    ax = pickTwo;
  });
  let pts = $state(null);
  const rev = $derived(keys.cellSelection);
  $effect(() => {
    rev;
    const [x, y] = ax;
    if (!x || !y) return;
    run("stats.scatter", { x, y, max: 6000 }).then((r) => (pts = r)).catch(() => (pts = null));
  });

  // Log axes for skewed, positive measurements (most marker intensities).
  const stat = (n) => measurements.find((m) => m.name === n);
  const logOf = (n) => { const s = stat(n); return !!s && s.min > 0 && s.max / s.min > 50; };
  const scale = (n) => {
    const s = stat(n); if (!s) return { f: (v) => v, inv: (v) => v, lo: 0, hi: 1 };
    const log = logOf(n);
    const f = log ? Math.log10 : (v) => v;
    return { f, inv: log ? (v) => 10 ** v : (v) => v, lo: f(s.min), hi: f(s.max) };
  };
  const sx = $derived(scale(ax[0])), sy = $derived(scale(ax[1]));

  let cv, W = $state(260);
  const H = 200;
  const X = (v) => ((sx.f(v) - sx.lo) / (sx.hi - sx.lo || 1)) * W;
  const Y = (v) => H - ((sy.f(v) - sy.lo) / (sy.hi - sy.lo || 1)) * H;
  $effect(() => {
    if (!cv || !pts) return;
    const d = devicePixelRatio || 1;
    cv.width = W * d; cv.height = H * d;
    const g = cv.getContext("2d");
    g.scale(d, d);
    g.clearRect(0, 0, W, H);
    const picked = new Set(pts.selected);
    const any = picked.size > 0;
    const colours = pts.classes.map((c) => classColor(c));
    for (let i = 0; i < pts.x.length; i++) {
      if (pts.x[i] == null || pts.y[i] == null) continue;
      const on = picked.has(i);
      g.globalAlpha = any ? (on ? 0.9 : 0.15) : 0.5;
      g.fillStyle = any && on ? "#ffffff" : colours[pts.class[i]];
      g.fillRect(X(pts.x[i]) - 0.75, Y(pts.y[i]) - 0.75, 1.6, 1.6);
    }
  });

  let box = $state(null), start = null;
  const at = (e) => { const r = cv.getBoundingClientRect(); return [Math.max(0, Math.min(W, ((e.clientX - r.left) / r.width) * W)), Math.max(0, Math.min(H, ((e.clientY - r.top) / r.height) * H))]; };
  function down(e) { cv.setPointerCapture(e.pointerId); start = at(e); box = null; }
  function move(e) { if (!start) return; const p = at(e); box = { x: Math.min(p[0], start[0]), y: Math.min(p[1], start[1]), w: Math.abs(p[0] - start[0]), h: Math.abs(p[1] - start[1]) }; }
  let picked = $state(null);
  async function up() {
    start = null;
    if (!box || box.w < 3 || box.h < 3) { box = null; return; }
    const vx = (px) => sx.inv(sx.lo + (px / W) * (sx.hi - sx.lo));
    const vy = (py) => sy.inv(sy.lo + ((H - py) / H) * (sy.hi - sy.lo));
    const [x0, x1, y0, y1] = [vx(box.x), vx(box.x + box.w), vy(box.y + box.h), vy(box.y)];
    const r = await act("selection.set", { query: { kind: "lasso", x: ax[0], y: ax[1], points: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] } });
    if (r) picked = r;
  }
  function clear() { box = null; picked = null; act("selection.clear"); }
  // Class shares among the picked cells, from the sample.
  const top = $derived.by(() => {
    if (!pts?.selected?.length) return [];
    const by = new Map();
    for (const i of pts.selected) by.set(pts.class[i], (by.get(pts.class[i]) ?? 0) + 1);
    const n = pts.selected.length;
    return [...by].map(([k, c]) => ({ name: pts.classes[k], f: c / n })).sort((a, b) => b.f - a.f).slice(0, 4);
  });
  const selectedCells = $derived(viewer.page?.slide?.cells_selected ?? 0);
  const short = (n) => n?.replace(/^(Cell|Nucleus|Cytoplasm|Membrane): /, "").replace(/ mean$/, "");
</script>
<div class="explore">
  <div class="axes">
    {#each [0, 1] as k}
      <label>{k ? "Up" : "Across"}
        <select value={ax[k]} onchange={(e) => { ax[k] = e.currentTarget.value; box = null; }}>
          {#each measurements as m (m.name)}<option value={m.name}>{short(m.name)}</option>{/each}
        </select>
      </label>
    {/each}
  </div>
  <div class="plot" bind:clientWidth={W} style:height="{H}px">
    <canvas bind:this={cv} onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up}
      aria-label="{short(ax[1])} against {short(ax[0])}, one dot per cell"></canvas>
    {#if box}<i style:left="{box.x}px" style:top="{box.y}px" style:width="{box.w}px" style:height="{box.h}px"></i>{/if}
  </div>
  {#if selectedCells}
    <p class="big">{selectedCells.toLocaleString()} <small>of {(pts?.cells ?? 0).toLocaleString()} cells picked</small> <button class="quiet" onclick={clear}>Clear</button></p>
    {#if top.length}<ul class="bars">{#each top as t}<li><span>{t.name || "No class"}</span><i><b style:width="{t.f * 100}%" style:background={classColor(t.name)}></b></i><small>{Math.round(t.f * 100)}%</small></li>{/each}</ul>{/if}
  {:else}<p class="facts">Drag a box on the plot to pick cells. They light up on the slide.{pts && pts.step > 1 ? ` Showing 1 in ${pts.step} cells.` : ""}</p>{/if}
</div>
