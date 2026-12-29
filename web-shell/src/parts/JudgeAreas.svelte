<script>
  // A sample of a slide's areas, one at a time: the slide goes to each, and
  // the person says whether it can be used. What the checks said of them is
  // not told, and their outlines are put away meanwhile.
  import { tick, untrack } from "svelte";
  import { here } from "../lib/here.svelte.js";
  import { judging } from "../lib/multiplexqc.svelte.js";
  import { act, ui } from "../lib/shell.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  import Icon from "./Icon.svelte";
  let { item, value, slide, locked = false, pick } = $props();

  const areas = $derived(item.areas ?? []);
  const said = $derived(new Map((value ?? []).map((j) => [j.area, j])));
  const whole = (j) => !!j && (j.verdict !== "some" || j.markers?.length > 0);
  const left = $derived(areas.filter((a) => !whole(said.get(a.area))).length);
  let i = $state(untrack(() => Math.max(0, areas.findIndex((a) => !whole(said.get(a.area))))));
  const a = $derived(areas[i]);
  const now = $derived(a && said.get(a.area));

  const ready = $derived(viewer.page?.place?.slide === slide && !!viewer.page?.place?.view);
  // To the area, in the part of the canvas that no card or sheet covers.
  function look() {
    if (!a) return;
    const [x0, y0, x1, y1] = viewer.page?.parts?.slide ?? [0, 0, 390, 400];
    const { left: l, right: r, top: t, bottom: b } = here.pad;
    const [w, h] = [Math.max(100, x1 - x0 - l - r), Math.max(100, y1 - y0 - t - b)];
    const zoom = (0.86 * Math.min(w, h)) / item.side;
    const at = [a.x + item.side / 2, a.y + item.side / 2];
    judging.area = { slide, x: a.x, y: a.y, side: item.side };
    void act("view.set", { center: [at[0] + (r - l) / 2 / zoom, at[1] + (b - t) / 2 / zoom], zoom });
  }
  $effect(() => {
    void i, slide;
    if (ready) untrack(look);
  });
  $effect(() => () => {
    judging.area = null;
  });

  // One channel by itself, as a fault of one marker drowns in the rest, and
  // dimmer or brighter, as one is not seen in a stain that fills the range.
  // What was on, and its ranges, come back with "Together" and at the end.
  const channels = $derived((viewer.page?.slide?.display?.channels ?? []).map((c, k) => ({ name: c.name, on: c.visible, min: c.min, max: c.max, top: c.stats?.max, k })));
  // The markers to judge first, the nuclear stain on hand to lay under them.
  const nuclear = $derived(channels.find((c) => /dapi|hoechst|\bdna/i.test(c.name))?.k);
  const markers = $derived(channels.toSorted((a, b) => (item.markers ?? []).includes(b.name) - (item.markers ?? []).includes(a.name)));
  let under = $state(false);
  let alone = $state(null);
  // Kept on this device too: the slide's look is saved as it changes, and the
  // page may be closed with one channel on.
  const AT = untrack(() => `patina.look:${slide}:${item.areas?.map((a) => a.area).join()}`);
  const store = (v) => {
    try {
      if (v) localStorage.setItem(AT, JSON.stringify(v));
      else localStorage.removeItem(AT);
    } catch {} // private windows
  };
  let before = null;
  const set = (index, args) => void act("image.set-channel", { index, ...args, pane: 0 });
  const begin = () => {
    if (!before) store((before = $state.snapshot(channels)));
  };
  const view = () => {
    for (const c of channels) {
      const on = alone == null ? before[c.k].on : c.k === alone || (under && c.k === nuclear);
      if (c.on !== on) set(c.k, { visible: on });
    }
  };
  function solo(k) {
    begin();
    alone = k;
    view();
  }
  function lay() {
    under = !under;
    view();
  }
  // The channel looked at, or all that are on.
  function light(by) {
    begin();
    for (const c of channels) if (alone == null ? c.on : c.k === alone) set(c.k, { max: c.min + (c.max - c.min) * by });
  }
  // Where the tissue is a small part of the slide, the usual range turns its
  // stained cells into solid blocks. They start dimmer here, from the look
  // that a page closed halfway left behind.
  let started = false;
  $effect(() => {
    if (started || locked || !ready || !channels.length || channels.some((c) => c.top == null)) return;
    started = true;
    untrack(() => {
      try {
        const left = JSON.parse(localStorage.getItem(AT));
        if (left?.length === channels.length) before = left;
      } catch {}
      begin();
      for (const c of channels) {
        const was = before[c.k];
        const by = Math.min(4, Math.max(1, c.top / Math.max(was.max, 1e-6) / 2));
        set(c.k, { visible: was.on, min: was.min, max: was.min + (was.max - was.min) * by });
      }
    });
  });
  /// Put the slide's look back.
  function back() {
    for (const c of channels) {
      const was = before[c.k];
      if (c.on !== was.on || c.max !== was.max) set(c.k, { visible: was.on, min: was.min, max: was.max });
    }
    store((before = null));
  }
  /// The same, while it is still this slide on the canvas.
  export function restore() {
    if (before && viewer.page?.place?.slide === slide) back();
  }
  $effect(() => () => untrack(restore));

  const SAYS = [["use", "Can be used"], ["some", "Not for some markers"], ["leave-out", "Leave it out"], ["cannot-tell", "Can't tell"]];
  const keep = (j) => pick([...(value ?? []).filter((x) => x.area !== j.area), j].sort((x, y) => x.area - y.area));
  function next() {
    // The next one without an answer, or just the next.
    const order = areas.map((_, k) => (i + 1 + k) % areas.length);
    const to = order.find((k) => !whole(said.get(areas[k].area)));
    if (to != null && to !== i) i = to;
  }
  let more = $state();
  async function say(verdict) {
    keep({ area: a.area, verdict, ...(verdict === "some" && { markers: now?.markers ?? [] }), ...(["some", "leave-out"].includes(verdict) && now?.why && { why: now.why }) });
    if (["use", "cannot-tell"].includes(verdict)) return void setTimeout(next, 150);
    await tick();
    more?.scrollIntoView({ block: ui.phone ? "start" : "nearest" });
  }
  const flip = (k, v) => keep({ ...now, [k]: (now[k] ?? []).includes(v) ? now[k].filter((x) => x !== v) : [...(now[k] ?? []), v] });
</script>

{#if !a}
  <p class="facts">The slide has no areas to judge.</p>
{:else}
  <div class="line at">
    <button class="icon" aria-label="Previous area" onclick={() => (i = (i + areas.length - 1) % areas.length)}><Icon name="left" /></button>
    <strong role="status">Area {i + 1} of {areas.length}</strong>
    <button class="icon" aria-label="Next area" onclick={() => (i = (i + 1) % areas.length)}><Icon name="right" /></button>
    <button class="quiet" onclick={look} title="Bring the area back into view">Show it</button>
  </div>
  <div class="dots" aria-hidden="true">{#each areas as x, k (x.area)}<i class={{ now: k === i, yes: whole(said.get(x.area)), out: whole(said.get(x.area)) && ['some', 'leave-out'].includes(said.get(x.area).verdict) }}></i>{/each}</div>
  {#if channels.length > 1}
    <div class="chips see" role="group" aria-label="Look at one channel">
      <button aria-pressed={alone == null} onclick={() => solo(null)}>Together</button>
      {#each markers as c (c.k)}<button aria-pressed={alone === c.k} onclick={() => solo(c.k)}>{c.name}</button>{/each}
    </div>
    <div class="chips" role="group" aria-label="How it is shown">
      <button onclick={() => light(2)}>Dimmer</button>
      <button onclick={() => light(0.5)}>Brighter</button>
      {#if alone != null && nuclear != null && alone !== nuclear}<button aria-pressed={under} onclick={lay}>With {channels[nuclear].name}</button>{/if}
    </div>
  {/if}
  <p class="facts ask">{item.question} Judge what is inside the white frame{item.markers?.length && item.markers.length < 4 ? `, for ${item.markers.join(", ")}` : ""}. Zoom in to tell blur from sharp.</p>
  <div class="choices" role="group" aria-label={item.question}>
    {#each SAYS as [v, name] (v)}<button aria-pressed={now?.verdict === v} disabled={locked} onclick={() => say(v)}>{name}</button>{/each}
  </div>
  <div class="more" bind:this={more}>
  {#if now?.verdict === "some"}
    <p class="facts ask">Which markers can't be used here?</p>
    <div class="chips" role="group" aria-label="Markers that can't be used here">
      {#each item.markers as m (m)}<button aria-pressed={(now.markers ?? []).includes(m)} disabled={locked} onclick={() => flip("markers", m)}>{m}</button>{/each}
    </div>
  {/if}
  {#if ["some", "leave-out"].includes(now?.verdict)}
    <p class="facts ask">What is wrong? (optional)</p>
    <div class="chips" role="group" aria-label="What is wrong?">
      {#each item.faults as f (f.key)}<button aria-pressed={(now.why ?? []).includes(f.key)} disabled={locked} onclick={() => flip("why", f.key)}>{f.name}</button>{/each}
    </div>
    {#if left}<button class="next" disabled={!whole(now)} onclick={next}>Next area</button>{/if}
  {/if}
  </div>
  {#if !locked}<p class="facts" role="status">{left ? `${left} still to judge on this slide. Your answers are kept on this device until you save.` : "Every area on this slide is judged."}</p>{/if}
{/if}

<style>
  .at { justify-content: flex-start; }
  .dots { display: flex; flex-wrap: wrap; gap: 4px; } .dots i { width: 8px; height: 8px; border-radius: 50%; background: var(--raise); }
  .dots .yes { background: var(--acc); } .dots .out { background: #f0d68a; } .dots .now { box-shadow: 0 0 0 2px var(--text); }
  @media (max-width: 720px) { .see { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; margin-right: -14px; } .see button { flex: none; } }
  .choices { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; }
  .choices button, .next { min-height: 44px; background: var(--raise); border-radius: 8px; font-weight: 600; }
  .choices button[aria-pressed="true"] { background: var(--acc); color: #0c1a17; }
  .next { width: 100%; }
  .more { scroll-margin-top: 64px; display: grid; gap: 10px; } .more:empty { display: none; }
  .ask { margin-bottom: -4px; }
</style>
