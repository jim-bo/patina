<script>
  // Curves over distance between two classes of cells, one plot at a time.
  // What each plot holds comes with the result, as in the Mac app.
  const { curves } = $props();
  // Purple is an AI's (rule AI-1 in docs/design.md), so it is not here.
  const HUES = ["#338ced", "#e76624", "#00a888", "#d28e05", "#d55181", "#8fbf3f", "#4fc9d9", "#c8b28a"];
  const H = 190, L = 48, R = 14, T = 10, B = 24;
  let width = $state(320), picked = $state("G-cross"), over = $state(null);
  const v = $derived(curves.views.find((v) => v.name === picked) ?? curves.views[0]);
  const at = $derived(curves.at_um);
  const last = $derived(at.at(-1));
  const all = $derived(v.lines.flatMap((l) => l.values.map((y) => y ?? 0)));
  const top = $derived(Math.max(v.unit === "%" ? 10 : 1, ...all));
  const low = $derived(Math.min(0, ...all));
  // Zero in the middle's place where the curves go below it.
  const marks = $derived([low, low < 0 ? 0 : top / 2, top]);
  const x = (um) => L + (um / last) * (width - L - R);
  const y = (n) => T + (1 - Math.min(1, (n - low) / ((top - low) * 1.08))) * (H - T - B);
  const path = (l) => l.values.map((n, i) => [at[i], n]).filter(([, n]) => n != null).map(([a, n], i) => `${i ? "L" : "M"}${x(a).toFixed(1)} ${y(n).toFixed(1)}`).join("");
  const known = $derived((v.range ?? []).map(([a, b], i) => [at[i], a, b]).filter(([, a]) => a != null));
  const band = $derived(known.length < 2 ? "" : `M${known.map(([r, , b]) => `${x(r)} ${y(b)}`).join("L")}L${known.toReversed().map(([r, a]) => `${x(r)} ${y(a)}`).join("L")}Z`);
  const colour = (l) => (l.reference ? "#969ca1" : HUES[l.hue % HUES.length]);
  // Chance is dashed, and a second line to compare with is dotted.
  const dash = (l) => (!l.reference ? undefined : l.name.startsWith("Chance") ? "5 4" : "1.5 4");
  const figure = (n) => (n == null ? "–" : v.unit === "%" ? `${n.toFixed(0)}%` : v.unit === "×" ? (n === 0 ? "0×" : n >= 10 ? `${n.toFixed(0)}×` : n < 1.995 ? `${n.toFixed(2)}×` : `${n.toFixed(1)}×`) : `${n.toFixed(0)} ${v.unit}`);
  const now = $derived(over ?? at.length - 1);
  // A finger leaves its number standing, as it hides the plot while it is there.
  function point(e) {
    const box = e.currentTarget.getBoundingClientRect();
    const share = (e.clientX - box.left - L) / (width - L - R);
    over = Math.min(at.length, Math.max(1, Math.round(share * at.length))) - 1;
  }
</script>

<h4>Curves over distance</h4>
<div class="pick" role="group" aria-label="Which curve">
  {#each curves.views as o (o.name)}<button class="quiet" aria-pressed={o.name === v.name} onclick={() => (picked = o.name)}>{o.name}</button>{/each}
</div>
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="plot" bind:clientWidth={width}>
  <svg {width} height={H} viewBox="0 0 {width} {H}" role="img" aria-label="{v.name} up to {last} µm: {v.lines.map((l) => `${l.name}, ${figure(l.values.at(-1))} at the end`).join('; ')}"
    onpointermove={point} onpointerdown={point} onpointerleave={(e) => e.pointerType === "mouse" && (over = null)}>
    {#each marks as m, i (i)}{@const s = i / 2}<line x1={L} x2={width - R} y1={y(m)} y2={y(m)} /><text x={L - 7} y={y(m) + 4} text-anchor="end">{figure(m)}</text><text x={x(last * s)} y={H - 6} text-anchor={s === 1 ? "end" : "middle"}>{+(last * s).toFixed(1)} µm</text>{/each}
    {#if band}<path class="range" d={band} />{/if}
    {#each v.lines as l (l.name)}<path d={path(l)} stroke={colour(l)} stroke-dasharray={dash(l)} />{/each}
    {#if over != null}<line class="at" x1={x(at[over])} x2={x(at[over])} y1={T} y2={H - B} />{/if}
  </svg>
</div>
<p class="facts">At {+at[now].toFixed(1)} µm:</p>
<ul>{#each v.lines as l (l.name)}<li><svg class="key" width="16" height="4"><path d="M0 2H16" stroke={colour(l)} stroke-dasharray={dash(l)} /></svg>{l.name}: <b>{figure(l.values[now])}</b></li>{/each}</ul>
<p class="facts">{v.text}</p>

<style>
  h4 { margin: 14px 0 4px; font-size: 14px; } p { margin: 2px 0; }
  .pick { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 6px; } .pick button { border: 1px solid var(--line); } .pick [aria-pressed="true"] { border-color: var(--text); }
  .plot { overflow: hidden; touch-action: pan-y; cursor: crosshair; } svg { display: block; }
  line { stroke: #30343b; } .at { stroke: var(--text); } path { fill: none; stroke-width: 2; stroke-linejoin: round; } .range { fill: #969ca14d; }
  text { fill: var(--muted); font-size: 12px; }
  ul { list-style: none; margin: 2px 0 6px; padding: 0; } li { display: flex; align-items: center; gap: 7px; } .key { flex: none; } b { font-weight: 600; }
</style>
