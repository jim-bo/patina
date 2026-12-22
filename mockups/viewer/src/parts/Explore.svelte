<script>
  // Two markers against each other for the cells in the sharp area. Drag a
  // box to pick cells: they light up on the slide.
  import { m, cells, MARKERS, TYPES, redraw } from "../lib/state.svelte.js";
  import { tick } from "svelte";
  let result = $state(), cv, W = $state(260); const H = 190;
  let box = $state(null), start = null;
  const ix = $derived(MARKERS.indexOf(m.axes[0])), iy = $derived(MARKERS.indexOf(m.axes[1]));
  const X = (v) => (v / 255) * W, Y = (v) => H - (v / 255) * H;
  $effect(() => {
    m.loading; m.hiddenTypes.length; const r = cells.region; if (!cv || !r) return;
    const d = 2; cv.width = W * d; cv.height = H * d; const g = cv.getContext("2d"); g.scale(d, d); const off = new Set(m.hiddenTypes);
    g.globalAlpha = 0.45;
    TYPES.forEach((t, k) => { if (off.has(k)) return; g.fillStyle = t.color; for (let i = k ? 0 : 0; i < r.n; i++) if (r.type[i] === k) g.fillRect(X(r.log[i * 12 + ix]) - 0.6, Y(r.log[i * 12 + iy]) - 0.6, 1.3, 1.3); });
  });
  const at = (e) => { const r = cv.getBoundingClientRect(); return [Math.max(0, Math.min(W, ((e.clientX - r.left) / r.width) * W)), Math.max(0, Math.min(H, ((e.clientY - r.top) / r.height) * H))]; };
  function down(e) { cv.setPointerCapture(e.pointerId); start = at(e); box = null; }
  function move(e) { if (!start) return; const p = at(e); box = { x: Math.min(p[0], start[0]), y: Math.min(p[1], start[1]), w: Math.abs(p[0] - start[0]), h: Math.abs(p[1] - start[1]) }; }
  function up() {
    start = null; if (!box || box.w < 3 || box.h < 3) return clear();
    const r = cells.region, mask = new Uint8Array(r.n), by = TYPES.map(() => 0), off = new Set(m.hiddenTypes); let n = 0;
    for (let i = 0; i < r.n; i++) { const x = X(r.log[i * 12 + ix]), y = Y(r.log[i * 12 + iy]); if (!off.has(r.type[i]) && x >= box.x && x <= box.x + box.w && y >= box.y && y <= box.y + box.h) { mask[i] = 1; n++; by[r.type[i]]++; } }
    cells.pickedMask = mask; m.picked = { n, by, of: r.n }; m.cellsOn = true; redraw.fn();
    tick().then(() => result?.scrollIntoView({ block: "nearest" }));
  }
  function clear() { box = null; cells.pickedMask = null; m.picked = null; redraw.fn(); }
  $effect(() => () => { cells.pickedMask = null; m.picked = null; });
  const top = $derived(m.picked ? TYPES.map((t, i) => ({ ...t, n: m.picked.by[i] })).filter((t) => t.n).sort((a, b) => b.n - a.n).slice(0, 4) : []);
</script>
<div class="explore">
  <div class="axes">{#each [0, 1] as k}<label>{k ? "Up" : "Across"}<select value={m.axes[k]} onchange={(e) => { m.axes[k] = e.target.value; clear(); }}>{#each MARKERS as n}<option>{n}</option>{/each}</select></label>{/each}</div>
  <div class="plot" bind:clientWidth={W} style:height="{H}px"><canvas bind:this={cv} onpointerdown={down} onpointermove={move} onpointerup={up} aria-label="{m.axes[1]} against {m.axes[0]}, one dot per cell"></canvas>{#if box}<i style:left="{box.x}px" style:top="{box.y}px" style:width="{box.w}px" style:height="{box.h}px"></i>{/if}</div>
  {#if m.picked}
    <p class="big">{m.picked.n.toLocaleString()} <small>of {m.picked.of.toLocaleString()} cells picked</small> <button class="quiet" onclick={clear}>Clear</button></p>
    <ul class="bars" bind:this={result}>{#each top as t}<li><span>{t.name}</span><i><b style:width="{(t.n / m.picked.n) * 100}%" style:background={t.color}></b></i><small>{Math.round((t.n / m.picked.n) * 100)}%</small></li>{/each}</ul>
  {:else}<p class="facts">Drag a box on the plot to pick cells. They light up on the slide.</p>{/if}
</div>
