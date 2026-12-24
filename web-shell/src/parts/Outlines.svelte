<script>
  // What others have outlined on this scan and published: each structure
  // with its colour, a click to go to where most of it is, and an eye to
  // hide it. Who made the outlines, and whether a person checked them,
  // stands above them.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, say } from "../lib/shell.svelte.js";
  import Eye from "./Eye.svelte";
  import Icon from "./Icon.svelte";
  let { published, done = () => {} } = $props();

  const read = $derived(viewer.page?.series?.outlines ?? []);
  const slices = ([a, b]) => (a === b ? `slice ${a + 1}` : `slices ${a + 1} to ${b + 1}`);
  const again = () => run("series.outlines", { sources: published.map((o) => o.source) }).catch(say);
  function go(source, number) {
    act("series.structure", { source, number, go: true });
    done();
  }
</script>

{#each published as o (o.source)}
  {@const m = read.find((x) => x.source === o.source)}
  <div class="published">
    <p class="facts">{o.made}. Published by {o.by} (<a href="https://doi.org/{o.doi}" target="_blank" rel="noopener">source</a>, {o.licence}).</p>
    {#if m?.status === "ready"}
      <ul class="anns" aria-label="Published outlines">
        {#each m.structures as s (s.number)}
          <li class="line">
            {#if s.slices}
              <button title="Go to the slice that shows most of it" onclick={() => go(o.source, s.number)}><i class="dot" style:background={s.color}></i><span>{s.name}</span><small>{slices(s.slices)}</small></button>
              <Eye on={s.on} label={s.name} flip={() => act("series.structure", { source: o.source, number: s.number, on: !s.on })} />
            {:else}<span class="facts">{s.name}: not on this scan</span>{/if}
          </li>
        {/each}
      </ul>
      {#if !m.here}<p class="facts">These are on another series of this study.</p>{/if}
      {#if m.off_slices}<p class="facts">Part of this lies between the scan's slices and isn't shown.</p>{/if}
    {:else if m?.status === "failed"}
      <p class="facts" role="alert">These outlines could not be shown: {m.error}</p>
      <button class="add" onclick={again}><Icon name="undo" size={15} />Try again</button>
    {:else}<p class="facts" role="status">Loading the outlines…</p>{/if}
  </div>
{/each}
