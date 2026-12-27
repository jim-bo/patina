<script>
  // How long patients lived: Kaplan-Meier curves the server worked out, split
  // by one field. Under the plot, how many were still followed.
  import { pts, filtering, many, pText } from "../lib/patients.svelte.js";
  const s = $derived(pts.sum.survival);
  // Purple is an AI's (rule AI-1 in docs/design.md), so it is not here.
  const HUES = ["#338ced", "#e76624", "#00a888", "#d28e05", "#d55181"];
  const GREEN = "#00a888", GREY = "#a8adb5";
  /// A value keeps its colour while the filter changes who is counted.
  const colours = $derived.by(() => {
    if (s.by === "group") return s.curves.map((c) => (c.label === "Everyone else" ? GREY : GREEN));
    if (!s.by) return [GREEN];
    const bars = pts.sum.charts.find((c) => c.field === s.by)?.bars ?? [];
    const own = s.curves.map((c) => bars.findIndex((b) => b.value === c.value));
    return s.curves.map((_, i) => HUES[own.every((k) => k >= 0 && k < HUES.length) ? own[i] : i]);
  });

  const H = 240, L = 44, R = 12, T = 10, B = 26;
  let width = $state(480);
  const last = $derived(Math.max(1, ...s.curves.map((c) => c.steps.at(-1)[0])));
  // Years, or months where nobody was followed for three.
  const unit = $derived(last > 3 * 365.25 ? { days: 365.25, one: "year", name: "years" } : { days: 30.4375, one: "month", name: "months" });
  const step = $derived([1, 2, 3, 5, 6, 10, 12, 20].find((k) => last / unit.days / k <= (width < 420 ? 5 : 8)) ?? 30);
  /// Ticks for the patients followed no further, unless they would hide the line.
  const ticked = (c) => c.censored.length > 0 && c.censored.length <= 150;
  const ticks = $derived(Array.from({ length: Math.floor(last / unit.days / step) + 1 }, (_, i) => i * step));
  const x = (days) => L + (days / last) * (width - L - R);
  const y = (p) => T + (1 - p) * (H - T - B);
  const path = (c) => c.steps.slice(1).reduce((d, [t, p]) => `${d}H${x(t).toFixed(1)}V${y(p).toFixed(1)}`, `M${x(0)} ${y(1)}`);
  const alive = (c, t) => (t > c.steps.at(-1)[0] ? null : (c.steps.findLast((k) => k[0] <= t) ?? [0, 1])[1]);
  const followed = (c, t) => c.died.filter((d) => d >= t).length + c.censored.filter((d) => d >= t).length;
  const pc = (p) => (p == null ? "nobody followed this long" : `${Math.round(100 * p)}% alive`);

  let when = $state(null);
  function point(e) {
    const box = e.currentTarget.getBoundingClientRect();
    when = Math.min(last, Math.max(0, ((e.clientX - box.left - L) / (width - L - R)) * last));
  }
  const small = $derived(s.curves.some((c) => c.patients < 10));
</script>

<section class="card wide" aria-label="Overall survival">
  <header>
    <h3>Overall survival</h3>
    <label>Compare by
      <select bind:value={pts.by}>
        <option value="">Nothing, all together</option>
        <option value="group" disabled={!filtering() && pts.by !== "group"}>These patients and everyone else{filtering() ? "" : " (filter first)"}</option>
        {#each s.choices as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
  </header>
  {#if !s.curves.length}
    <p class="muted">None of these patients has both a follow-up time and a vital status.</p>
  {:else}
    <ul class="legend">
      {#each s.curves as c, i (c.label)}
        <li><i style:background={colours[i]}></i><span>{c.label}<small>{many(c.patients, "patient")}, {many(c.deaths, "death")}{#if when != null}{" · "}<b>{pc(alive(c, when))}</b>{/if}</small></span></li>
      {/each}
    </ul>
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="plot" bind:clientWidth={width}>
      <svg {width} height={H} viewBox="0 0 {width} {H}" role="img" aria-label="Share of patients alive over {(last / unit.days).toFixed(1)} {unit.name}: {s.curves.map((c) => `${c.label}, ${pc(c.steps.at(-1)[1])} at the end`).join('; ')}"
        onpointermove={point} onpointerdown={point} onpointerleave={() => (when = null)}>
        {#each [0, 0.25, 0.5, 0.75, 1] as p (p)}<line class={{ axis: !p }} x1={L} x2={width - R} y1={y(p)} y2={y(p)} /><text x={L - 7} y={y(p) + 4} text-anchor="end">{100 * p}%</text>{/each}
        {#each ticks as t (t)}<text x={x(t * unit.days)} y={H - 7} text-anchor="middle">{t}</text>{/each}
        {#each s.curves as c, i (c.label)}
          <path d={path(c)} stroke={colours[i]} />
          {#if ticked(c)}{#each c.censored as t, k (k)}<line class="cut" style:stroke={colours[i]} x1={x(t)} x2={x(t)} y1={y(alive(c, t)) - 4} y2={y(alive(c, t)) + 4} />{/each}{/if}
        {/each}
        {#if when != null}<line class="at" x1={x(when)} x2={x(when)} y1={T} y2={H - B} />{/if}
      </svg>
    </div>
    <p class="foot">{when != null ? `At ${(when / unit.days).toFixed(1)} ${unit.name}` : `${unit.name[0].toUpperCase()}${unit.name.slice(1)} of follow-up.${s.curves.some(ticked) ? " A tick is a patient whose follow-up ended there, alive." : ""}`}</p>
    <div class="risk">
      <table>
        <thead><tr><th scope="col">Still followed at {unit.one}</th>{#each ticks as t (t)}<th scope="col">{t}</th>{/each}</tr></thead>
        <tbody>{#each s.curves as c (c.label)}<tr><th scope="row">{c.label}</th>{#each ticks as t (t)}<td>{followed(c, t * unit.days)}</td>{/each}</tr>{/each}</tbody>
      </table>
    </div>
    <p class="foot">
      {s.p != null ? `Log-rank ${pText(s.p)}. ` : ""}Kaplan-Meier estimate, not adjusted for age, treatment or anything else.
      {#if small}A group has fewer than 10 patients, so its curve says little. {/if}
      {#if s.unknown}Left out: {many(s.unknown, "patient")} without a follow-up time or vital status. {/if}
      {#if s.no_group}Not in a curve: {many(s.no_group, "patient")} whose value is not stated, is one of several, or is a rare one. {/if}
    </p>
  {/if}
</section>

<style>
  .legend { list-style: none; margin: 0 0 6px; padding: 0; display: flex; flex-wrap: wrap; gap: 6px 20px; }
  .legend li { display: flex; gap: 8px; } .legend i { flex: none; width: 16px; height: 3px; border-radius: 2px; margin-top: 10px; }
  small { display: block; color: var(--muted); } small b { color: var(--text); font-weight: 600; }
  .plot { overflow: hidden; touch-action: pan-y; } svg { display: block; }
  line { stroke: #30343b; } .axis { stroke: #6b727d; } .at { stroke: var(--text); } .cut { stroke-width: 1.5; }
  path { fill: none; stroke-width: 2; stroke-linejoin: round; } text { fill: var(--muted); font-size: 12px; }
  .risk { overflow-x: auto; } table { width: 100%; border-collapse: collapse; font-size: 13px; font-variant-numeric: tabular-nums; }
  th, td { text-align: right; padding: 3px 6px; font-weight: 400; } th:first-child { text-align: left; padding-left: 0; } thead { color: var(--muted); }
</style>
