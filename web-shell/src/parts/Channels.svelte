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

  // Clean names from the dataset's mapping: published and clean side by
  // side, before anyone takes them, and the way back.
  let names = $state(null);
  let dialog = $state();
  // An approved draft is a saved panel; this is what to call it.
  let panel = $state("");
  const NOTE = { offered: "Cleaner names are available.", update: "Newer names are available.", draft: "A draft of cleaner names is ready.", panel: "A saved panel fits these channels.", on: "Clean names, with sources." };
  const clean = $derived(display?.clean_names);
  const mayChange = $derived(!!clean?.may_change);
  async function review() {
    names = await act("channels.clean-names");
    panel = names?.draft?.name ?? "";
    if (names) dialog.showModal();
  }
  async function take(slides) {
    dialog.close();
    await act("channels.clean-names", { action: names.state === "on" ? "remove" : "apply", slides, ...(undecided ? { panel } : {}) });
  }
  async function discard() {
    dialog.close();
    await act("mapping.discard");
  }
  const undecided = $derived(["draft", "panel"].includes(names?.state));
  const INTRO = {
    panel: "Names from a panel approved in this project. Nothing changes until you approve them here too. The file keeps its own names, and you can go back.",
    on: "These slides show clean names. The file keeps its own.",
    draft: "A draft for you to review. Nothing changes until you approve it. The file keeps its own names, and you can go back.",
  };
  const unsettled = $derived((names?.channels ?? []).filter((c) => c.question).length);
  const verb = $derived({ on: "Use published names", draft: "Approve for this slide", panel: "Approve for this slide" }[names?.state] ?? "Use clean names");
  const origin = $derived.by(() => {
    const d = names?.draft;
    if (!d?.from) return "";
    return ` From the panel ${d.from}${d.new ? `; ${d.new} ${d.new === 1 ? "channel" : "channels"} to look at` : ""}.`;
  });
  const about = (c) => [c.name, ...(c.about ?? [])].join("\n");
  const viewTip = (v) => v.fits
    ? [v.markers.join(", "), v.about, v.published && v.published !== v.name ? `Published as ${v.published}` : ""].filter(Boolean).join("\n")
    : `This slide lacks ${v.missing.join(", ")}`;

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
  // Where the two handles lie on each other, the first move says which is
  // meant: down is black, up is full colour (as in the Mac app).
  let held = null;
  const hold = (c) => (held = { meet: to(c, c.max) - to(c, c.min) < 20, which: null });
  function range(c, end, input) {
    let v = from(c, +input.value);
    if (held?.meet) held.which ??= +input.value < to(c, c.min) - 3 ? "min" : +input.value > to(c, c.max) + 3 ? "max" : null;
    const which = held?.meet ? held.which : end;
    if (which) v = which === "min" ? Math.min(v, c.max - 1e-3) : Math.max(v, c.min + 1e-3);
    // Each stands where its number is, also when held back by the other.
    input.value = to(c, which === end ? v : c[end]);
    if (!which) return;
    soon(`${c.i}${which}`, () => set(c, { [which]: v }));
  }
  const fmt = (x) => (Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
  const setAdjust = (k, v) => soon(k, () => change("image.adjust", { [k]: Number(v) }));
</script>
{#if !display}<p class="empty">Open a slide to change how it looks.</p>
{:else if channels.length}
  {#snippet line(label)}<div class="line wrap"><small>{NOTE[clean.state]}</small><button class="quiet" onclick={review}>{label}</button></div>{/snippet}
  {#if clean && clean.state !== "on" && mayChange}{@render line("Review…")}{/if}
  {#if showViews && views.length}
    <div class="chips views" role="group" aria-label="Saved views">
      {#each views as v (v.name)}<button aria-pressed={v.shown} disabled={!v.fits} title={viewTip(v)} onclick={() => change("channels.view", { name: v.name })}>{v.name}</button>{/each}
    </div>
  {/if}
  <ul class="channels">
    {#each on as c (c.i)}
      <li>
        <div class="line">
          <label class="colour" style:background={c.color} title="Change {c.name}'s colour"><input type="color" value={c.color} aria-label="{c.name} colour" onchange={(e) => set(c, { color: e.currentTarget.value })} /></label>
          <strong title={about(c)}>{c.name}</strong>
          <button class="quiet" aria-label="Auto range for {c.name}" title="Set {c.name}'s range automatically" onclick={() => set(c, { range: "auto" })}>Auto</button>
          <button class="icon" aria-label="Hide {c.name}" title="Hide {c.name}" onclick={() => set(c, { visible: false })}><Icon name="eye" /></button>
        </div>
        <div class="range" style:--c={c.color} style:--a="{to(c, c.min) / 10}%" style:--b="{to(c, c.max) / 10}%">
          <input type="range" min="0" max="1000" value={to(c, c.min)} aria-label="{c.name}: black at" aria-valuetext={fmt(c.min)} onpointerdown={() => hold(c)} onpointerup={() => (held = null)} oninput={(e) => range(c, "min", e.currentTarget)} />
          <input type="range" min="0" max="1000" value={to(c, c.max)} aria-label="{c.name}: full colour at" aria-valuetext={fmt(c.max)} onpointerdown={() => hold(c)} onpointerup={() => (held = null)} oninput={(e) => range(c, "max", e.currentTarget)} />
        </div>
        <!-- The same words as the Mac app (`channels_ui.rs`). -->
        <div class="ends">
          <small title="Pixels with this value or less are black. Changes the picture only, not measurements.">Black at <b>{fmt(c.min)}</b></small>
          <small title="Pixels with this value or more have the channel's full colour. Changes the picture only, not measurements.">Full colour at <b>{fmt(c.max)}</b></small>
        </div>
      </li>
    {/each}
  </ul>
  {#if off.length}
    <div class="chips add" role="group" aria-label="Show a channel">
      {#each off as c (c.i)}<button title="Show {about(c)}" onclick={() => set(c, { visible: true })}><i class="dot" style:background={c.color}></i>{c.name}</button>{/each}
    </div>
  {/if}
  <div class="line wrap">
    <button class="quiet" title="Every channel: black at its background, brightest 0.1% of pixels saturated" onclick={() => change("image.auto-range")}>Auto all</button>
    <button class="quiet" title="Every channel: its smallest to largest value" onclick={() => change("image.min-max-range")}>Min/Max</button>
    <button class="quiet" title="Every channel: the whole pixel range" onclick={() => change("image.full-range")}>Full range</button>
    <button class="quiet" title="Default colours, all shown, Auto range" onclick={() => change("image.reset-channels")}>Reset</button>
  </div>
  {#if clean?.state === "on"}{@render line("Details")}{/if}
  <dialog class="names" bind:this={dialog} aria-label="Channel names" onclose={() => (names = null)}>
    {#if names}
      <h2>Channel names</h2>
      <p>{INTRO[names.state] ?? "Clean names for this dataset. The file keeps its own, and you can go back."}</p>
      {#if names.draft}
        <p><small>Drafted by {names.draft.by}, {names.draft.at.slice(0, 10)}.{names.draft.approved_by ? ` Approved by ${names.draft.approved_by}.` : ""}{origin}{unsettled ? ` ${unsettled} not settled: published name kept.` : ""}</small></p>
      {/if}
      {#if names.problems.length}
        <div class="problems" role="alert"><strong>The draft has mistakes and cannot be approved yet</strong><ul>{#each names.problems as p (p)}<li>{p}</li>{/each}</ul></div>
      {/if}
      <div class="scroll">
        <table>
          <thead><tr><th>Published</th><th>Shown as</th><th>Dye</th><th>Shows</th></tr></thead>
          <tbody>{#each names.channels as c (c.published)}{#if c.question}<tr class="open"><td>{c.published}{#if c.new}<small class="new" title="Not in the saved panel, or stained with another antibody">new</small>{/if}</td><td>not changed</td><td colspan="2">{c.question}</td></tr>{:else}<tr title={c.lines.join("\n")}><td>{c.published}{#if c.new}<small class="new" title="The saved panel does not settle this one">new</small>{/if}</td><td><strong>{c.label}</strong>{#if c.dye}<small>{c.dye}</small>{/if}</td><td>{c.dye ?? ""}</td><td>{c.shows ?? ""}{#if c.note}<small class="note">Note: {c.note}</small>{/if}</td></tr>{/if}{/each}</tbody>
        </table>
        {#if names.groups.length}<h3>Views</h3>{/if}
        <ul>{#each names.groups as g (g.name)}<li title={g.about}><strong>{g.name}</strong>{g.published ? (g.published === g.name ? "" : ` (was ${g.published})`) : " (new)"}: {g.markers.join(", ")}</li>{/each}</ul>
        {#if names.panel}<h3>Why these markers</h3><p>{names.panel}</p>{/if}
        <h3>Sources</h3>
        <ul>{#each names.sources as s (s.text)}<li>{#if s.url}<a href={s.url} target="_blank" rel="noreferrer">{s.text}</a>{:else}{s.text}{/if}</li>{/each}</ul>
      </div>
      {#if mayChange && undecided}<label class="panel-name">Save as panel <input type="text" bind:value={panel} title="The next slides with these channels can start from it" /></label>{/if}
      <div class="line wrap">
        {#if mayChange}
          <button class={names.state === "on" ? "quiet" : "primary"} disabled={names.problems.length > 0} onclick={() => take("open")}>{verb}</button>
          {#if names.slides > 1}<button class="quiet" disabled={names.problems.length > 0} onclick={() => take("project")}>{undecided ? "Approve for" : "On"} {names.slides} slides</button>{/if}
          {#if names.state === "draft"}<button class="quiet" onclick={discard}>Discard draft</button>{/if}
        {/if}
        <button class="quiet" onclick={() => dialog.close()}>Close</button>
      </div>
    {/if}
  </dialog>
{:else}
  <div class="adjust">
    {#each [["brightness", "Brightness", -1, 1], ["contrast", "Contrast", 0, 4], ["gamma", "Gamma", 0.1, 5]] as [k, n, lo, hi]}
      <label>{n}<input type="range" min={lo} max={hi} step="0.01" value={adjust[k]} aria-label={n} oninput={(e) => setAdjust(k, e.currentTarget.value)} /><output>{adjust[k].toFixed(2)}</output></label>
    {/each}
    <button class="quiet" onclick={() => change("image.reset")}>Reset</button>
  </div>
{/if}
