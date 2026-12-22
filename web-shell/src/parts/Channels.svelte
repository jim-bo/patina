<script>
  // Channels in use get a row (colour, display range, Auto, hide); the rest
  // wait as chips, so twelve or forty markers never push the card off the
  // screen. A brightfield slide gets brightness, contrast and gamma.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys } from "../lib/shell.svelte.js";
  import { untrack } from "svelte";
  import Icon from "./Icon.svelte";
  // `pane` is the slide on the canvas these are for: 0 is the main one, 1 and
  // up are Compare's others, "overlay" the one laid over the main one.
  let { views: showViews = true, pane = 0 } = $props();

  const display = $derived(pane === 0 ? viewer.page?.slide?.display : viewer.page?.panes?.find((p) => p.pane === pane)?.display);
  // Always said, or the viewer changes the pane last pressed.
  const change = (id, args) => act(id, { ...args, pane });
  const channels = $derived((display?.channels ?? []).map((c, i) => ({ ...c, i })));
  const on = $derived(channels.filter((c) => c.visible));
  const off = $derived(channels.filter((c) => !c.visible));
  const adjust = $derived(display?.adjust ?? { brightness: 0, contrast: 1, gamma: 1 });

  let views = $state([]);
  // Read again when channels are shown, hidden or recoloured, so the view on
  // screen is the one marked.
  const shown = $derived(on.map((c) => c.i + c.color).join());
  $effect(() => {
    keys.slide;
    shown;
    pane;
    if (!untrack(() => channels.length)) return void (views = []);
    run("channels.views", { pane }).then((r) => (views = r.views ?? [])).catch(() => (views = []));
  });

  // Sliders send at most one command per frame while dragged.
  const waiting = new Map();
  function soon(key, f) {
    const first = !waiting.has(key);
    waiting.set(key, f);
    if (first) requestAnimationFrame(() => { const g = waiting.get(key); waiting.delete(key); g(); });
  }
  // The slider runs to a little past the brightest pixel seen, on a
  // square-root scale: most of the signal sits low.
  const top = (c) => { const m = Math.max(c.stats?.max ?? 0, c.max, 1); return m > 255 ? Math.ceil(m * 1.05) : 255; };
  const to = (c, v) => Math.sqrt(Math.max(0, v) / top(c)) * 1000;
  const from = (c, p) => (p / 1000) ** 2 * top(c);
  const set = (c, args) => change("image.set-channel", { index: c.i, ...args });
  function range(c, which, p) {
    let v = from(c, +p);
    v = which === "min" ? Math.min(v, c.max - 1e-3) : Math.max(v, c.min + 1e-3);
    soon(`${c.i}${which}`, () => set(c, { [which]: v }));
  }
  const fmt = (x) => (Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
  const setAdjust = (k, v) => soon(k, () => change("image.adjust", { [k]: Number(v) }));
</script>
{#if !display}<p class="empty">Open a slide to change how it looks.</p>
{:else if channels.length}
  {#if showViews && views.length}
    <div class="chips views" role="group" aria-label="Saved views">
      {#each views as v (v.name)}<button aria-pressed={v.shown} disabled={!v.fits} title={v.fits ? v.markers.join(", ") : `This slide lacks ${v.missing.join(", ")}`} onclick={() => change("channels.view", { name: v.name })}>{v.name}</button>{/each}
    </div>
  {/if}
  <ul class="channels">
    {#each on as c (c.i)}
      <li>
        <div class="line">
          <label class="colour" style:background={c.color} title="Change {c.name}'s colour"><input type="color" value={c.color} aria-label="{c.name} colour" onchange={(e) => set(c, { color: e.currentTarget.value })} /></label>
          <strong title={c.name}>{c.name}</strong><small>{fmt(c.min)} – {fmt(c.max)}</small>
          <button class="quiet" title="Set {c.name}'s range automatically" onclick={() => set(c, { range: "auto" })}>Auto</button>
          <button class="icon" aria-label="Hide {c.name}" title="Hide {c.name}" onclick={() => set(c, { visible: false })}><Icon name="eye" /></button>
        </div>
        <div class="range" style:--c={c.color} style:--a="{to(c, c.min) / 10}%" style:--b="{to(c, c.max) / 10}%">
          <input type="range" min="0" max="1000" value={to(c, c.min)} aria-label="{c.name} darkest value" oninput={(e) => range(c, "min", e.currentTarget.value)} />
          <input type="range" min="0" max="1000" value={to(c, c.max)} aria-label="{c.name} brightest value" oninput={(e) => range(c, "max", e.currentTarget.value)} />
        </div>
      </li>
    {/each}
  </ul>
  {#if off.length}
    <div class="chips add" role="group" aria-label="Show a channel">
      {#each off as c (c.i)}<button title="Show {c.name}" onclick={() => set(c, { visible: true })}><i class="dot" style:background={c.color}></i>{c.name}</button>{/each}
    </div>
  {/if}
  <div class="line wrap">
    <button class="quiet" title="Every channel: black at its background, brightest 0.1% of pixels saturated" onclick={() => change("image.auto-range")}>Auto all</button>
    <button class="quiet" title="Every channel: its smallest to largest value" onclick={() => change("image.min-max-range")}>Min/Max</button>
    <button class="quiet" title="Every channel: the whole pixel range" onclick={() => change("image.full-range")}>Full range</button>
    <button class="quiet" title="Default colours, all shown, Auto range" onclick={() => change("image.reset-channels")}>Reset</button>
  </div>
{:else}
  <div class="adjust">
    {#each [["brightness", "Brightness", -1, 1], ["contrast", "Contrast", 0, 4], ["gamma", "Gamma", 0.1, 5]] as [k, n, lo, hi]}
      <label>{n}<input type="range" min={lo} max={hi} step="0.01" value={adjust[k]} aria-label={n} oninput={(e) => setAdjust(k, e.currentTarget.value)} /><output>{adjust[k].toFixed(2)}</output></label>
    {/each}
    <button class="quiet" onclick={() => change("image.reset")}>Reset</button>
  </div>
{/if}
