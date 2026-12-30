<script>
  // Prediction layers (PredictionMap and ScoredPoints) on the open slide:
  // visibility, opacity, channel, colourmap, cut-off threshold, "Top tiles" /
  // "Top points" jumping, A - B comparison, and removal (with Undo).
  import { tick } from "svelte";
  import { viewer } from "../lib/viewer.svelte.js";
  import { act, ui } from "../lib/shell.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import Eye from "./Eye.svelte";

  let { done = () => {} } = $props();

  const layers = $derived(viewer.page?.slide?.predictions ?? []);
  const rows = $derived(
    layers.map((p) => {
      const display = p.display ?? {};
      const range = display.range ?? p.value_range ?? [0, 1];
      const opacity = display.opacity ?? 0.55;
      const threshold = display.threshold ?? range[0];
      const what = p.kind === "points" ? "point" : "tile";
      const prov = provenanceLine(p.provenance);
      return { p, display, range, opacity, threshold, what, prov };
    }),
  );
  const maps = $derived(layers.filter((l) => l.kind === "map" && l.provenance?.method !== "compare"));
  const editable = $derived(!viewOnly());

  const COLORMAPS = [
    ["viridis", "Viridis"],
    ["magma", "Magma"],
    ["diverging", "Diverging"],
    ["categorical", "Categorical"],
  ];

  // Throttle slider drags to one viewer command per animation frame.
  const waiting = new Map();
  function soon(key, fn) {
    const first = !waiting.has(key);
    waiting.set(key, fn);
    if (first) {
      requestAnimationFrame(() => {
        const run = waiting.get(key);
        waiting.delete(key);
        run();
      });
    }
  }

  function setLayer(id, args) {
    act("predictions.set", { id, ...args });
  }

  async function jumpTop(p, delta) {
    const total = p.shown ?? p.count ?? 0;
    if (!total) return;
    // The first press goes to the best one.
    const next = p.top_index == null ? 0 : Math.max(0, Math.min(total - 1, p.top_index + delta));
    const to = { id: p.id, index: next };
    // A phone's tray goes, and the steps after this one are over the slide.
    // Before the slide moves, so that the tile lands in the part left clear.
    if (ui.phone) ui.stepping = { slide: viewer.page.place.slide, layer: to.id };
    done();
    await tick();
    act("predictions.top", to);
  }

  function provenanceLine(prov) {
    if (!prov) return "";
    return [prov.method, prov.version, prov.created_by].filter(Boolean).join(" · ");
  }

  // Most often the coordinates are at another level, or in µm.
  function outsideWords(p, what) {
    const n = p.outside_count ?? 0;
    if (!n) return "";
    if (p.outside === "wholly") return n === 1 ? `Its ${what} lies outside the slide` : `All ${n.toLocaleString()} ${what}s lie outside the slide`;
    return n === 1 ? `1 ${what} lies outside the slide` : `${n.toLocaleString()} ${what}s lie outside the slide`;
  }

  function fmtNum(x) {
    if (x == null || Number.isNaN(x)) return "—";
    return Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2);
  }
</script>

{#if rows.length}
  <ul class="preds" role="list" aria-label="Prediction layers">
    {#each rows as { p, display, range, opacity, threshold, what, prov } (p.id)}
      <li class="pred-item">
        <div class="pred-head">
          <Eye
            on={p.visible !== false}
            label={p.name}
            flip={() => setLayer(p.id, { visible: p.visible === false })}
          />
          <strong class="pred-name" title={p.id}>{p.name}</strong>
          <small class="pred-count">{(p.shown ?? p.count) < p.count ? `${p.shown.toLocaleString()} of ` : ""}{(p.count ?? 0).toLocaleString()} {what}{p.count === 1 ? "" : "s"}</small>
        </div>

        {#if p.outside_count}
          <p class="pred-outside" role="note">{outsideWords(p, what)}. Its coordinates should be pixels at full resolution, counted from the slide's top left corner.</p>
        {/if}
        {#if !p.provenance?.reviewed}
          <p class="pred-badge" role="note">Unreviewed model output</p>
        {/if}
        {#if prov}
          <p class="pred-prov">{prov}</p>
        {/if}
        {#if p.provenance?.run?.limits}
          <p class="pred-limits">{p.provenance.run.limits}</p>
        {/if}

        {#if p.visible !== false}
          <div class="pred-controls">
            <div class="pred-row">
              <label for="pred-op-{p.id}">Opacity</label>
              <input
                id="pred-op-{p.id}"
                type="range"
                min="0"
                max="1"
                step="0.01"
                value={opacity}
                aria-valuetext="{Math.round(opacity * 100)}%"
                oninput={(e) => {
                  const v = Number(e.currentTarget.value);
                  soon(`op:${p.id}`, () => setLayer(p.id, { opacity: v }));
                }}
              />
              <output for="pred-op-{p.id}">{Math.round(opacity * 100)}%</output>
            </div>

            {#if p.kind === "map" && (p.channels?.length ?? 0) > 1}
              <div class="pred-row">
                <label for="pred-ch-{p.id}">Channel</label>
                <select
                  id="pred-ch-{p.id}"
                  value={display.channel ?? 0}
                  onchange={(e) => setLayer(p.id, { channel: Number(e.currentTarget.value) })}
                >
                  {#each p.channels as cname, ci (ci)}
                    <option value={ci}>{cname}</option>
                  {/each}
                </select>
              </div>
            {/if}

            <div class="pred-row">
              <label for="pred-cm-{p.id}">Colours</label>
              <select
                id="pred-cm-{p.id}"
                value={display.colormap ?? "viridis"}
                onchange={(e) => setLayer(p.id, { colormap: e.currentTarget.value })}
              >
                {#each COLORMAPS as [val, label] (val)}
                  <option value={val}>{label}</option>
                {/each}
              </select>
            </div>

            {#if range[1] > range[0]}
              <div class="pred-row">
                <label for="pred-th-{p.id}">Cut-off</label>
                <input
                  id="pred-th-{p.id}"
                  type="range"
                  min={range[0]}
                  max={range[1]}
                  step={(range[1] - range[0]) / 200}
                  value={threshold}
                  aria-valuetext={display.threshold == null ? "Off" : fmtNum(threshold)}
                  oninput={(e) => {
                    const v = Number(e.currentTarget.value);
                    const next = Math.abs(v - range[0]) < (range[1] - range[0]) * 1e-4 ? null : v;
                    soon(`th:${p.id}`, () => setLayer(p.id, { threshold: next }));
                  }}
                />
                <output for="pred-th-{p.id}">{display.threshold == null ? "Off" : fmtNum(threshold)}</output>
              </div>
            {/if}

            <div class="pred-actions">
              {#if (p.shown ?? p.count ?? 0) > 0 && p.outside !== "wholly"}
                <button
                  type="button"
                  class="quiet"
                  aria-label="Previous top {what} for {p.name}"
                  onclick={() => jumpTop(p, -1)}
                >Top {what} ◀</button>
                <button
                  type="button"
                  class="quiet"
                  aria-label="Next top {what} for {p.name}"
                  onclick={() => jumpTop(p, 1)}
                >▶</button>
                {#if p.top_index != null}<small class="pred-rank">#{p.top_index + 1}</small>{/if}
              {/if}
              {#if editable}
                <button
                  type="button"
                  class="quiet pred-remove"
                  aria-label="Remove {p.name}"
                  onclick={() => act("predictions.remove", { id: p.id })}
                >Remove</button>
              {/if}
            </div>
          </div>
        {/if}
      </li>
    {/each}
  </ul>

  {#if editable && maps.length >= 2}
    <div class="pred-compare">
      <button
        type="button"
        class="quiet"
        title="Create a diverging difference map (A − B) across matching tiles"
        onclick={() => act("predictions.compare", { a: maps[0].id, b: maps[1].id })}
      >Compare {maps[0].name} − {maps[1].name}</button>
    </div>
  {/if}
{:else}
  <p class="empty">No prediction layers on this slide.</p>
{/if}

<style>
  .preds {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .pred-item {
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--line);
  }
  .pred-item:last-child {
    border-bottom: none;
    padding-bottom: 0;
  }
  .pred-head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .pred-name {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
    font-size: 13px;
  }
  .pred-count {
    color: var(--soft, var(--muted));
    white-space: nowrap;
  }
  .pred-outside {
    margin: 0;
    font-size: 12px;
    color: #e6b85c;
  }
  .pred-badge {
    margin: 0;
    font-size: 11px;
    color: #e6b85c;
  }
  .pred-prov {
    margin: 0;
    font-size: 11px;
    color: var(--soft, var(--muted));
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pred-limits {
    margin: 0;
    font-size: 12px;
  }
  .pred-controls {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 2px;
  }
  .pred-row {
    display: grid;
    grid-template-columns: 56px 1fr auto;
    align-items: center;
    gap: 6px;
    font-size: 12px;
  }
  .pred-row label {
    color: var(--soft, var(--muted));
  }
  .pred-row input[type="range"] {
    width: 100%;
    min-block-size: 24px;
    accent-color: var(--acc, var(--accent));
    cursor: pointer;
  }
  .pred-row input[type="range"]:focus-visible,
  .pred-row select:focus-visible {
    outline: 2px solid var(--acc, var(--accent));
    outline-offset: 2px;
  }
  .pred-row select {
    grid-column: 2 / span 2;
    min-block-size: 26px;
    background: var(--raise, var(--raised));
    color: var(--text);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 2px 6px;
    font-size: 12px;
  }
  .pred-row output {
    min-width: 34px;
    text-align: right;
    font-variant-numeric: tabular-nums;
    color: var(--soft, var(--muted));
  }
  .pred-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-top: 2px;
  }
  .pred-actions button {
    min-block-size: 24px;
    min-inline-size: 24px;
  }
  .pred-rank {
    color: var(--soft, var(--muted));
    font-variant-numeric: tabular-nums;
  }
  .pred-remove {
    margin-left: auto;
  }
  .pred-compare {
    margin-top: 8px;
  }
</style>
