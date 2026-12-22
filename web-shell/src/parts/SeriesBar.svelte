<script>
  // The slice viewer's controls, for a CT, MR or PET series: which series of
  // the study, window presets, invert, the corner text, fit; on a phone the
  // W/L switch (one finger sets window/level instead of moving through
  // slices). The canvas does the rest: wheel or swipe for slices, drag for
  // window/level, pinch or right-drag to zoom. State comes from
  // window.patina.page().series, which changes as slices load and scroll.
  import { viewer } from "../lib/viewer.svelte.js";
  import { ui, act } from "../lib/shell.svelte.js";

  const s = $derived(viewer.page?.series);
  const presets = $derived(s?.presets ?? []);
  const pick = (e) => act("series.choose", { index: Number(e.currentTarget.value) });
  const preset = (n) => act("series.window", { preset: n });
</script>

{#if s && !s.opening}
  <div class={["float", "seriesbar", { phone: ui.phone }]} role="toolbar" aria-label="Series">
    {#if s.series.length > 1}
      <label class="pick"><span class="sr-only">Series</span>
        <select value={s.current} onchange={pick}>
          {#each s.series as label, i (i)}<option value={i}>{label}</option>{/each}
        </select>
      </label>
    {:else}
      <strong class="label">{s.series[0]}</strong>
    {/if}
    <i class="bar"></i>
    {#if ui.phone}
      <label class="pick"><span class="sr-only">Window</span>
        <select value={s.preset ?? ""} onchange={(e) => preset(e.currentTarget.value)}>
          {#if !s.preset}<option value="">W {Math.round(s.window[0])} L {Math.round(s.window[1])}</option>{/if}
          {#each presets as n (n)}<option value={n}>{n}</option>{/each}
        </select>
      </label>
      <button aria-pressed={s.touch_window} title="One finger sets window/level" onclick={() => act("series.touch-window")}>W/L</button>
    {:else}
      <div class="chips" role="group" aria-label="Window">
        {#each presets as n (n)}<button aria-pressed={s.preset === n} onclick={() => preset(n)}>{n}</button>{/each}
      </div>
    {/if}
    <i class="bar"></i>
    <button aria-pressed={s.invert} onclick={() => act("series.invert")}>Invert</button>
    <button aria-pressed={s.overlay} title="Slice, location and window over the image" onclick={() => act("series.overlay")}>Overlay</button>
    <button onclick={() => act("series.zoom", { fit: true })}>Fit</button>
  </div>
  {#if !s.overlay}
    <div class="float slicepos" role="status" aria-live="off">
      {s.slice + 1} / {s.slices}{#if !s.done}<small> · {s.loaded} loaded</small>{/if}
    </div>
  {/if}
{/if}

<style>
  .seriesbar { left: 50%; transform: translateX(-50%); top: 12px; display: flex; align-items: center; gap: 4px; padding: 5px; max-width: calc(100% - 24px); flex-wrap: wrap; justify-content: center; }
  .seriesbar.phone { top: auto; bottom: 10px; width: calc(100% - 20px); max-width: none; }
  .seriesbar.phone .pick:first-child { flex: 1 1 100%; }
  .seriesbar.phone .pick:first-child select { width: 100%; max-width: none; }
  .seriesbar.phone .label { flex: 1 1 100%; text-align: center; }
  .seriesbar.phone .bar { display: none; }
  .seriesbar > * { flex-shrink: 0; }
  .seriesbar button { padding: 7px 11px; border-radius: 8px; white-space: nowrap; min-height: 36px; }
  .seriesbar button[aria-pressed="true"] { background: var(--acc); color: #0c1a17; }
  .seriesbar .chips { display: flex; gap: 2px; flex-wrap: wrap; }
  .seriesbar select { max-width: 15rem; min-height: 36px; background: var(--raise, #23262a); color: inherit; border: 0; border-radius: 8px; padding: 0 8px; }
  .seriesbar.phone select { max-width: 8rem; }
  .seriesbar.phone button { padding: 7px 8px; }
  .seriesbar .label { padding: 0 8px; white-space: nowrap; }
  .seriesbar .bar { width: 1px; height: 22px; background: var(--line, #ffffff22); margin: 0 3px; }
  .slicepos { right: 26px; bottom: 12px; padding: 6px 10px; font-variant-numeric: tabular-nums; }
  .seriesbar.phone ~ .slicepos { bottom: 116px; }
</style>
