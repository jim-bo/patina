<script>
  // A scan's window, as Channels is a slide's: the window presets, width
  // and level, invert; which series of the study; and the text in the
  // picture's corners.
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";

  const s = $derived(viewer.page?.series);
  const [w, l] = $derived(s?.window ?? [1, 0]);
  // Below 1 on a series whose values lie close together.
  const step = $derived(s?.window_step ?? 1);
  // Sliders reach well past what is set, further for wide windows.
  const reach = $derived(Math.max(2000, Math.ceil(Math.max(Math.abs(l), w) / step / 1000) * 1500) * step);
  const said = $derived(s?.window_text ?? [Math.round(w), Math.round(l)]);
  const set = (width, center) => act("series.window", { width: Math.max(step, width), center });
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
    <div class="chips" role="group" aria-label="Window preset">
      {#each s.presets as n (n)}<button aria-pressed={s.preset === n} onclick={() => act("series.window", { preset: n })}>{n}</button>{/each}
    </div>
    <div class="adjust">
      <label><span title="Window width: how wide a range of values runs from black to white">Window width (W)</span><input type="range" min={step} max={reach} {step} value={w} oninput={(e) => set(Number(e.currentTarget.value), l)} /><output>{said[0]}</output></label>
      <label><span title="Window level: the value shown as middle grey">Window level (L)</span><input type="range" min={-reach} max={reach} {step} value={l} oninput={(e) => set(w, Number(e.currentTarget.value))} /><output>{said[1]}</output></label>
    </div>
    <button class="switch" role="switch" aria-checked={s.invert} title="Show low values bright and high values dark" onclick={() => act("series.invert")}>Invert<i></i></button>
    <button class="switch" role="switch" aria-checked={s.overlay} title="Slice, location and window in the corners of the image" onclick={() => act("series.overlay")}>Overlay text<i></i></button>
    {#if s.error}<p class="facts" role="alert">Could not show this slice: {s.error}</p>{/if}
  </div>
{/if}
