<script>
  // How many patients have each value of one field. Grey is everyone, green
  // those who fit the filter. A click on a bar filters by it.
  import { pts, toggle, toggleBin, toggleMissing, chosen, filterOn, filtering, rangeText, tick, none, many } from "../lib/patients.svelte.js";
  let { chart } = $props();
  const most = $derived(Math.max(1, ...chart.bars.map((b) => b.all), chart.bars.length ? chart.missing.all : 0, ...chart.bins.map((b) => b.all)));
  const counted = (c) => (filtering() ? `${c.fit.toLocaleString("en")} of ${many(c.all, "patient")}` : many(c.all, "patient"));
  const part = (n) => `${(100 * n) / most}%`;
  const without = $derived(!!filterOn(chart.field)?.missing);
  // Labels under a histogram: about five, on the edges of its bars.
  const every = $derived(Math.max(1, Math.ceil(chart.bins.length / 5)));
  let pointed = $state(null);
  const range = $derived(filterOn(chart.field));
</script>

<section class="card" aria-label={chart.label}>
  <h3 title={chart.about}>{chart.label}</h3>
  {#if chart.bins.length}
    <div class="hist" role="group" aria-label="{chart.label}{chart.unit ? `, ${chart.unit}` : ''}">
      {#each chart.bins as b (b.from)}
        <button class={{ off: !chosen(chart.field, b) }} aria-pressed={!!range && range.from != null && chosen(chart.field, b)} aria-label="{rangeText(b, chart.unit)}: {counted(b)}"
          onclick={() => toggleBin(chart.field, b)} onpointerenter={() => (pointed = b)} onpointerleave={() => (pointed = null)} onfocus={() => (pointed = b)} onblur={() => (pointed = null)}>
          <u style:height={part(b.all)}></u><b style:height={part(b.fit)}></b>
        </button>
      {/each}
    </div>
    <div class="ticks" aria-hidden="true">
      {#each chart.bins as b, i (b.from)}{#if i % every === 0}<span style:left="{(100 * i) / chart.bins.length}%">{tick(b.from)}</span>{/if}{/each}
    </div>
    <p class="foot">{#if pointed}{rangeText(pointed, chart.unit)}: {counted(pointed)}{:else}{chart.unit || "Number"}{/if}</p>
    {#if chart.missing.all}
      <button class="ghost none" aria-pressed={without} onclick={() => toggleMissing(chart.field)}>{none(chart.field)}: {counted(chart.missing)}</button>
    {/if}
  {:else}
    <div class="bars">
      {#each chart.bars as b (b.value)}
        {@render bar(b.label, b, chosen(chart.field, b), !!filterOn(chart.field)?.any?.includes(b.value), () => toggle(chart.field, b.value))}
      {/each}
      {#if chart.missing.all}{@render bar("Not stated", chart.missing, !filterOn(chart.field) || without, without, () => toggleMissing(chart.field))}{/if}
    </div>
    {#if chart.more}<p class="foot">And {many(chart.more, "rarer value")}</p>{/if}
  {/if}
  {#if chart.note}<p class="foot">{chart.note}</p>{/if}
  {#if chart.details.length}<p class="foot" title="These may not be comparable with each other">Stated in different ways: {chart.details.join(", ")}</p>{/if}
</section>

{#snippet bar(label, c, on, pressed, act)}
  <button class={["bar", { off: !on }]} aria-pressed={pressed} aria-label="{label}: {counted(c)}" title="{label}: {counted(c)}" onclick={act}>
    <span class="l">{label}</span>
    <i><u style:width={part(c.all)}></u><b style:width={part(c.fit)}></b></i>
    <span class="n">{c.fit.toLocaleString("en")}</span>
  </button>
{/snippet}

<style>
  .bars { display: grid; gap: 2px; }
  .bar { display: grid; grid-template-columns: minmax(70px, 38%) 1fr 40px; align-items: center; gap: 8px; width: 100%; text-align: left; background: transparent; border-color: transparent; padding: 4px 6px; margin: 0; font-size: 14px; }
  .bar:hover, .hist button:hover { background: var(--raised); }
  .bar[aria-pressed="true"] { background: #0f3a33; border-color: #00a888; }
  /* Whole, on as many lines as it takes: cut short, two values can read the same. */
  .l { white-space: normal; overflow-wrap: anywhere; line-height: 1.25; } .n { text-align: right; font-variant-numeric: tabular-nums; }
  i { position: relative; height: 12px; display: block; }
  u, b { position: absolute; left: 0; background: #59606b; }
  i u, i b { top: 0; bottom: 0; border-radius: 0 4px 4px 0; } i b { background: #00a888; }
  .off b { background: #858d99; } .off .l, .off .n { color: var(--muted); }
  .hist { display: flex; align-items: stretch; height: 112px; gap: 2px; border-bottom: 1px solid var(--line); }
  .hist button { flex: 1; min-width: 0; position: relative; padding: 0; border: 0; border-radius: 4px 4px 0 0; background: transparent; }
  .hist u, .hist b { left: 0; right: 0; bottom: 0; border-radius: 4px 4px 0 0; } .hist b { background: #00a888; } .hist .off b { background: #858d99; }
  .ticks { position: relative; height: 18px; font-size: 12px; color: var(--muted); } .ticks span { position: absolute; padding-top: 2px; }
  .none { font-size: 13px; margin-top: 8px; } .none[aria-pressed="true"] { background: #0f3a33; border-color: #00a888; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .bar, .none { min-height: 44px; } }
</style>
