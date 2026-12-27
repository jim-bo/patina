<script>
  // Two numbers of each patient against each other. A dot opens its patient.
  import { pts, filtering, num, tick, many, homeOf, keyOf } from "../lib/patients.svelte.js";
  import { href } from "../lib/router.svelte.js";
  let { project, fields } = $props();
  const about = (id) => fields.find((f) => f.field === id);
  const name = (f) => (f.unit ? `${f.label}, ${f.unit}` : f.label);
  const H = 290, R = 12, T = 10, B = 26;
  let width = $state(480);
  let pointed = $state(null);
  const span = (k) => {
    const all = pts.sum.points.map((p) => p[k]);
    const [lo, hi] = [Math.min(...all), Math.max(...all)];
    const rough = Math.max((hi - lo) / 5, 1e-6), ten = 10 ** Math.floor(Math.log10(rough));
    const step = [1, 2, 5, 10].map((m) => m * ten).find((s) => s >= rough);
    const [a, b] = [Math.floor(lo / step), Math.max(Math.ceil(hi / step), Math.floor(lo / step) + 1)];
    return { a: a * step, b: b * step, ticks: Array.from({ length: b - a + 1 }, (_, i) => (a + i) * step) };
  };
  const X = $derived(span("x")), Y = $derived(span("y"));
  const L = $derived(16 + 7 * Math.max(4, ...Y.ticks.map((t) => tick(t).length)));
  const x = (v) => L + ((v - X.a) / (X.b - X.a)) * (width - L - R);
  const y = (v) => T + (1 - (v - Y.a) / (Y.b - Y.a)) * (H - T - B);
  // Those who fit lie on top.
  const points = $derived([...pts.sum.points].sort((p, q) => p.fit - q.fit));
  // Someone with several scans has a dot for each.
  const people = (all) => new Set(all.map(keyOf)).size;
  const [n, fit] = $derived([people(points), people(points.filter((p) => p.fit))]);
  const dots = $derived(points.length > n ? ` There are ${points.length} dots, one for each scan or slide.` : "");
</script>

<section class="card wide" aria-label="Patient by patient">
  <header>
    <h3>Patient by patient</h3>
    <label>Up<select bind:value={pts.y}>{#each fields as f (f.field)}<option value={f.field}>{f.label}</option>{/each}</select></label>
    <label>Across<select bind:value={pts.x}>{#each fields as f (f.field)}<option value={f.field}>{f.label}</option>{/each}</select></label>
  </header>
  {#if !points.length}
    <p class="muted">No patient has both.</p>
  {:else}
    <p class="foot">{name(about(pts.y))}</p>
    <div class="plot" bind:clientWidth={width}>
      <svg {width} height={H} viewBox="0 0 {width} {H}" role="group" aria-label="{name(about(pts.y))} against {name(about(pts.x))}, {many(n, 'patient')}">
        {#each Y.ticks as t (t)}<line x1={L} x2={width - R} y1={y(t)} y2={y(t)} /><text x={L - 7} y={y(t) + 4} text-anchor="end">{tick(t)}</text>{/each}
        {#each X.ticks as t (t)}<text x={x(t)} y={H - 7} text-anchor="middle">{tick(t)}</text>{/each}
        {#each points as p (`${keyOf(p)} ${p.image} ${p.x} ${p.y}`)}
          <a href={href.patient(homeOf(p, project), p)} tabindex="-1" aria-label="{p.id}: {num(p.y)} against {num(p.x)}" onpointerenter={() => (pointed = p)} onpointerleave={() => (pointed = null)}>
            <circle class="hit" cx={x(p.x)} cy={y(p.y)} r="10" /><circle class={{ off: !p.fit, on: pointed === p }} cx={x(p.x)} cy={y(p.y)} r={p.fit ? 4.5 : 3.5} />
          </a>
        {/each}
      </svg>
    </div>
    <p class="foot">{#if pointed}<strong>{pointed.id}</strong>: {num(pointed.y)} {about(pts.y).unit} against {num(pointed.x)} {about(pts.x).unit}{:else}{name(about(pts.x))}{/if}</p>
    <p class="foot">{filtering() ? `${fit} of ${many(n, "patient")} with both are in green.` : `${many(n, "patient")} with both.`}{dots} A dot opens its patient; the Patients tab lists the same numbers.</p>
  {/if}
</section>

<style>
  .plot { overflow: hidden; } svg { display: block; }
  line { stroke: #30343b; } text { fill: var(--muted); font-size: 12px; }
  circle { fill: #00a888; stroke: var(--panel); stroke-width: 1; } .off { fill: #6b727d; } .on { stroke: var(--text); stroke-width: 2; } .hit { fill: transparent; stroke: none; }
</style>
