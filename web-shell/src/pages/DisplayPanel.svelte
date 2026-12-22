<script>
  // The Display tab: for a multichannel slide, a row per channel (on/off,
  // colour, display range) with the range presets and saved channel views;
  // for a brightfield slide, brightness, contrast and gamma. All of it
  // through registry commands, as an agent would set it; the viewer's
  // page() reports the result back.
  import { viewer, run } from "../lib/viewer.svelte.js";

  let { act, slideKey } = $props();

  const display = $derived(viewer.page?.slide?.display);
  const channels = $derived(display?.channels ?? []);
  const multi = $derived(channels.length > 0);
  const adjust = $derived(display?.adjust ?? { brightness: 0, contrast: 1, gamma: 1 });

  // Saved channel views ("Immune 1"), read again for each slide.
  let views = $state([]);
  $effect(() => {
    slideKey;
    if (!multi) {
      views = [];
      return;
    }
    run("channels.views")
      .then((r) => (views = r.views ?? []))
      .catch(() => (views = []));
  });

  // Sliders send at most one command per frame while dragged.
  const waiting = new Map();
  function soon(key, f) {
    const first = !waiting.has(key);
    waiting.set(key, f);
    if (first)
      requestAnimationFrame(() => {
        const g = waiting.get(key);
        waiting.delete(key);
        g();
      });
  }

  /// The slider's top: a little past the brightest pixel the statistics
  /// saw, or the range itself when it reaches further.
  function top(c) {
    const m = Math.max(c.stats?.max ?? 0, c.max, 1);
    return m > 255 ? Math.ceil(m * 1.05) : 255;
  }
  const fmt = (x) => (Math.abs(x) >= 100 ? Math.round(x).toString() : Number(x).toFixed(2));
  const setChannel = (index, args) => act("image.set-channel", { index, ...args });

  function setRange(i, c, which, value) {
    let v = Number(value);
    if (!Number.isFinite(v)) return;
    // Keep min below max.
    if (which === "min") v = Math.min(v, c.max - 1e-3);
    else v = Math.max(v, c.min + 1e-3);
    soon(`${i}${which}`, () => setChannel(i, { [which]: v }));
  }
  const setAdjust = (key, value) => soon(key, () => act("image.adjust", { [key]: Number(value) }));
  const anyOn = $derived(channels.some((c) => c.visible));
</script>

{#if !display}
  <p class="muted">Open a slide to change how it looks.</p>
{:else if multi}
  <section aria-labelledby="ch-h">
    <div class="layer-head">
      <h2 id="ch-h">Channels <span class="muted">{channels.length}</span></h2>
      <button class="small" onclick={() => act(anyOn ? "image.hide-all-channels" : "image.show-all-channels")}>
        {anyOn ? "Hide all" : "Show all"}
      </button>
    </div>
    <ul class="channels">
      {#each channels as c, i (i)}
        <li class={{ off: !c.visible }}>
          <div class="ch-head">
            <label class="check">
              <input type="checkbox" checked={c.visible} onchange={(e) => setChannel(i, { visible: e.currentTarget.checked })} />
              <span class="name">{c.name}</span>
            </label>
            <input class="colour" type="color" value={c.color} aria-label={`${c.name} colour`}
              onchange={(e) => setChannel(i, { color: e.currentTarget.value })} />
          </div>
          <div class="range" style:--ch={c.color}>
            <input type="range" min="0" max={top(c)} step="any" value={c.min} aria-label={`${c.name} minimum`}
              oninput={(e) => setRange(i, c, "min", e.currentTarget.value)} />
            <input type="range" min="0" max={top(c)} step="any" value={c.max} aria-label={`${c.name} maximum`}
              oninput={(e) => setRange(i, c, "max", e.currentTarget.value)} />
          </div>
          <div class="nums">
            <input type="number" value={fmt(c.min)} aria-label={`${c.name} minimum value`}
              onchange={(e) => setRange(i, c, "min", e.currentTarget.value)} />
            <span class="muted small">to</span>
            <input type="number" value={fmt(c.max)} aria-label={`${c.name} maximum value`}
              onchange={(e) => setRange(i, c, "max", e.currentTarget.value)} />
            <button class="small ghost" title="Auto range for this channel" onclick={() => setChannel(i, { range: "auto" })}>Auto</button>
          </div>
        </li>
      {/each}
    </ul>
    <div class="row">
      <button title="Every channel: black at its background, brightest 0.1% of pixels saturated" onclick={() => act("image.auto-range")}>Auto</button>
      <button title="Every channel: its smallest to largest value" onclick={() => act("image.min-max-range")}>Min/Max</button>
      <button title="Every channel: the whole pixel range" onclick={() => act("image.full-range")}>Full range</button>
      <button class="ghost" title="Default colours, all shown, Auto range" onclick={() => act("image.reset-channels")}>Reset</button>
    </div>
  </section>

  {#if views.length}
    <section aria-labelledby="views-h">
      <h2 id="views-h">Channel views</h2>
      <ul class="chips">
        {#each views as v (v.name)}
          <li>
            <button aria-pressed={v.shown} aria-disabled={!v.fits} title={v.fits ? v.markers.join(", ") : `This slide lacks ${v.missing.join(", ")}`}
              onclick={() => v.fits && act("channels.view", { name: v.name })}>{v.name}</button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}
{:else}
  <section aria-labelledby="adj-h">
    <h2 id="adj-h">Brightness and contrast</h2>
    <label>Brightness <span class="muted small">{fmt(adjust.brightness)}</span>
      <input type="range" min="-1" max="1" step="0.01" value={adjust.brightness} oninput={(e) => setAdjust("brightness", e.currentTarget.value)} />
    </label>
    <label>Contrast <span class="muted small">{fmt(adjust.contrast)}</span>
      <input type="range" min="0" max="4" step="0.01" value={adjust.contrast} oninput={(e) => setAdjust("contrast", e.currentTarget.value)} />
    </label>
    <label>Gamma <span class="muted small">{fmt(adjust.gamma)}</span>
      <input type="range" min="0.1" max="5" step="0.01" value={adjust.gamma} oninput={(e) => setAdjust("gamma", e.currentTarget.value)} />
    </label>
    {#if Math.abs(adjust.gamma - 1) > 1e-3}
      <p class="muted small">Gamma is not 1, so mid-tones look lighter or darker than they are. Measurements use the raw pixels.</p>
    {/if}
    <div class="row">
      <button onclick={() => act("image.reset")}>Reset</button>
    </div>
  </section>
{/if}
