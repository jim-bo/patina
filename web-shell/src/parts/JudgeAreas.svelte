<script>
  // A sample of a slide's areas, one at a time: the slide goes to each, and
  // the person says whether it can be used. What the checks said of them is
  // not told, and their outlines are put away meanwhile.
  import { untrack } from "svelte";
  import { here } from "../lib/here.svelte.js";
  import { judging } from "../lib/multiplexqc.svelte.js";
  import { act, ui } from "../lib/shell.svelte.js";
  import { isOn, viewer } from "../lib/viewer.svelte.js";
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
  // The outlines would give the answer away.
  let hid = false;
  $effect(() => {
    if (!ready || locked) return;
    untrack(() => {
      if (isOn("view.qc-outlines")) {
        hid = true;
        void act("view.qc-outlines", { on: false });
      }
    });
  });
  $effect(() => () => {
    judging.area = null;
    if (hid) void act("view.qc-outlines", { on: true });
  });

  const SAYS = [["use", "Can be used"], ["some", "Not for some markers"], ["leave-out", "Leave it out"], ["cannot-tell", "Can't tell"]];
  const keep = (j) => pick([...(value ?? []).filter((x) => x.area !== j.area), j].sort((x, y) => x.area - y.area));
  function next() {
    // The next one without an answer, or just the next.
    const order = areas.map((_, k) => (i + 1 + k) % areas.length);
    const to = order.find((k) => !whole(said.get(areas[k].area)));
    if (to != null && to !== i) i = to;
  }
  async function say(verdict) {
    keep({ area: a.area, verdict, ...(verdict === "some" && { markers: now?.markers ?? [] }), ...(["some", "leave-out"].includes(verdict) && now?.why && { why: now.why }) });
    if (["use", "cannot-tell"].includes(verdict)) setTimeout(next, 150);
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
  <div class="dots" aria-hidden="true">{#each areas as x, k (x.area)}<i class={{ now: k === i, yes: whole(said.get(x.area)) }}></i>{/each}</div>
  <p class="facts ask">{item.question} Judge what is inside the white frame.</p>
  <div class="choices" role="group" aria-label={item.question}>
    {#each SAYS as [v, name] (v)}<button aria-pressed={now?.verdict === v} disabled={locked} onclick={() => say(v)}>{name}</button>{/each}
  </div>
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
  <p class="facts" role="status">{left ? `${left} still to judge on this slide. Your answers are kept on this device until you save.` : "Every area on this slide is judged."}</p>
  {#if ui.phone}<p class="facts">Channels is in the bar below: turn markers on and off there.</p>{/if}
{/if}

<style>
  .at { justify-content: flex-start; }
  .dots { display: flex; flex-wrap: wrap; gap: 4px; } .dots i { width: 8px; height: 8px; border-radius: 50%; background: var(--raise); }
  .dots .yes { background: var(--acc); } .dots .now { box-shadow: 0 0 0 2px var(--text); }
  .choices { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; }
  .choices button, .next { min-height: 44px; background: var(--raise); border-radius: 8px; font-weight: 600; }
  .choices button[aria-pressed="true"] { background: var(--acc); color: #0c1a17; }
  .next { width: 100%; }
  .ask { margin-bottom: -4px; }
</style>
