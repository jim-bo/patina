<script>
  // Channels in use get a full row; the rest wait as chips, so twelve or
  // forty markers never push the panel off the screen.
  import { m, slide, VIEWS, MARKER_NOTE, applyView, toggleChannel, autoRange } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  let { views = true } = $props();
  const on = $derived(m.channels.filter((c) => c.on)), off = $derived(m.channels.filter((c) => !c.on));
  // Sliders move on a square-root scale: most of the signal sits low.
  const to = (c, v) => Math.sqrt((v - c.lo) / (c.hi - c.lo)) * 1000, from = (c, p) => Math.round((p / 1000) ** 2 * (c.hi - c.lo) + c.lo);
  const path = (h) => `M0 24 ${h.map((v, i) => `L${(i / 47) * 100} ${24 - v * 0.22}`).join(" ")} L100 24Z`;
</script>
{#if slide().kind === "if"}
  {#if views}
    <div class="chips views" role="group" aria-label="Saved views">{#each VIEWS as v}<button aria-pressed={m.activeView === v.name} onclick={() => applyView(v)}>{v.name}</button>{/each}</div>
  {/if}
  <ul class="channels">
    {#each on as c (c.name)}
      <li>
        <div class="line">
          <label class="colour" style:background={c.color} title="Change {c.name}'s colour"><input type="color" bind:value={c.color} aria-label="{c.name} colour" /></label>
          <strong>{c.name}</strong><small>{MARKER_NOTE[c.name]}</small>
          <button class="quiet" title="Set the range automatically" onclick={() => autoRange(c)}>Auto</button>
          <button class="icon" aria-label="Hide {c.name}" title="Hide {c.name}" onclick={() => toggleChannel(c)}><Icon name="eye" /></button>
        </div>
        <div class="range" style:--c={c.color} style:--a="{to(c, c.min) / 10}%" style:--b="{to(c, c.max) / 10}%">
          <svg viewBox="0 0 100 24" preserveAspectRatio="none" aria-hidden="true"><path d={path(c.hist)} /></svg>
          <input type="range" min="0" max="1000" value={to(c, c.min)} aria-label="{c.name} darkest value" oninput={(e) => (c.min = Math.min(from(c, +e.target.value), c.max - 1))} />
          <input type="range" min="0" max="1000" value={to(c, c.max)} aria-label="{c.name} brightest value" oninput={(e) => (c.max = Math.max(from(c, +e.target.value), c.min + 1))} />
        </div>
      </li>
    {/each}
  </ul>
  {#if off.length}<div class="chips add" role="group" aria-label="Add a channel">{#each off as c (c.name)}<button title="Show {c.name} ({MARKER_NOTE[c.name]})" onclick={() => toggleChannel(c)}><i class="dot" style:background={c.color}></i>{c.name}</button>{/each}</div>{/if}
{:else}
  <div class="adjust">
    {#each [["brightness", "Brightness", -0.4, 0.4], ["contrast", "Contrast", 0.5, 2], ["gamma", "Gamma", 0.4, 2.2]] as [k, n, lo, hi]}
      <label>{n}<input type="range" min={lo} max={hi} step="0.01" bind:value={m.adjust[k]} /><output>{m.adjust[k].toFixed(2)}</output></label>
    {/each}
    <button class="quiet" onclick={() => (m.adjust = { brightness: 0, contrast: 1, gamma: 1 })}>Reset</button>
  </div>
{/if}
