<script>
  // A scan's contrast, as Channels is a slide's: the window presets, width
  // and level, invert; which series of the study; and the text in the
  // picture's corners.
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";

  const s = $derived(viewer.page?.series);
  const [w, l] = $derived(s?.window ?? [1, 0]);
  // Sliders reach well past what is set, further for wide windows.
  const reach = $derived(Math.max(2000, Math.ceil(Math.max(Math.abs(l), w) / 1000) * 1500));
  const set = (width, center) => act("series.window", { width: Math.max(1, width), center });
</script>

{#if s?.opening}
  <p class="facts">Reading the list of series…</p>
{:else if s}
  <div class="contrast">
    {#if s.series.length > 1}
      <label>Series
        <select aria-label="Series" value={s.current} onchange={(e) => act("series.choose", { index: Number(e.currentTarget.value) })}>
          {#each s.series as label, i (i)}<option value={i}>{label}</option>{/each}
        </select>
      </label>
    {/if}
    <div class="chips" role="group" aria-label="Contrast preset">
      {#each s.presets as n (n)}<button aria-pressed={s.preset === n} onclick={() => act("series.window", { preset: n })}>{n}</button>{/each}
    </div>
    <div class="adjust">
      <label><span title="Window width: how wide a range of values runs from black to white">Range</span><input type="range" min="1" max={reach} value={w} oninput={(e) => set(Number(e.currentTarget.value), l)} /><output>{Math.round(w)}</output></label>
      <label><span title="Window level: the value shown as middle grey">Middle</span><input type="range" min={-reach} max={reach} value={l} oninput={(e) => set(w, Number(e.currentTarget.value))} /><output>{Math.round(l)}</output></label>
    </div>
    <button class="switch" role="switch" aria-checked={s.invert} onclick={() => act("series.invert")}>Black on white<i></i></button>
    <button class="switch" role="switch" aria-checked={s.overlay} onclick={() => act("series.overlay")}>Text in the corners<i></i></button>
    {#if s.error}<p class="facts" role="alert">Could not show this slice: {s.error}</p>{/if}
  </div>
{/if}
