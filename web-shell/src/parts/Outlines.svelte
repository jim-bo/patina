<script>
  // Outlines on this scan: each structure with its colour, a click to go to
  // where most of it is, and an eye to hide it. Above them stands how they
  // were made: for those others published (`published`), who made them and
  // whether a person checked them; for those stored with the scan, what the
  // file says.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, say } from "../lib/shell.svelte.js";
  import Eye from "./Eye.svelte";
  import Icon from "./Icon.svelte";
  let { published = null, done = () => {} } = $props();

  /// A file with more structures than this is listed folded.
  const FOLDED = 8;
  let unfolded = $state({});
  const read = $derived(viewer.page?.series?.outlines ?? []);
  const shown = $derived(
    published
      ? published.map((o) => ({ ...o, mask: read.find((x) => x.source === o.source) }))
      : read.filter((m) => m.stored && m.status !== "elsewhere").map((m) => ({ source: m.source, mask: m })),
  );
  const elsewhere = $derived(published ? 0 : read.filter((m) => m.status === "elsewhere").length);
  const leftOut = $derived(published ? 0 : (viewer.page?.series?.outlines_left_out ?? 0));
  const slices = ([a, b]) => (a === b ? `slice ${a + 1}` : `slices ${a + 1} to ${b + 1}`);
  /// The volume of what Patina's model outlined; a minimum where it reaches
  /// the end of the scan.
  const volume = (s) => {
    const ml = s.volume_ml;
    const words = ml < 0.05 ? "< 0.1" : ml < 999.5 ? ml.toFixed(1) : Math.round(ml).toLocaleString("en-US");
    return `${s.reaches_end_of_scan ? "≥ " : ""}${words} mL`;
  };
  // Those that failed are read again, stored ones too.
  const again = () => run("series.outlines", { sources: read.filter((m) => !m.stored).map((m) => m.source) }).catch(say);
  function go(source, number) {
    act("series.structure", { source, number, go: true });
    done();
  }
</script>

{#each shown as { source, mask: m, ...o } (source)}
  <div class="published">
    {#if published}
      <p class="facts">{o.made}. Published by {o.by} (<a href="https://doi.org/{o.doi}" target="_blank" rel="noopener">source</a>, {o.licence}).</p>
    {:else}
      {@const title = m.title || "Untitled"}
      <div class="line">
        <p class="facts"><b>{title}</b><br />{m.how ?? ""}{m.by_patina ? " Nobody has checked these outlines or volumes." : ""}</p>
        {#if m.structures}
          {@const any = m.structures.some((s) => s.on)}
          <Eye on={any} label={`all of ${title}`} flip={() => act("series.structure", { source, on: !any })} />
        {/if}
      </div>
      {#if m.structures?.length > FOLDED}
        <button class="fold" aria-expanded={!!unfolded[source]} onclick={() => (unfolded[source] = !unfolded[source])}><Icon name={unfolded[source] ? "down" : "right"} size={14} />{m.structures.length} structures</button>
      {/if}
    {/if}
    {#if m?.status === "ready"}
      {#if published || m.structures.length <= FOLDED || unfolded[source]}
      <ul class="anns" aria-label={published ? "Published outlines" : m.title || "Outlines stored with the scan"}>
        {#each m.structures as s (s.number)}
          <li class="line">
            {#if s.slices}
              <button title="Go to the slice that shows most of it" onclick={() => go(source, s.number)}><i class="dot" style:background={s.color}></i><span>{s.name}</span><small title={s.reaches_end_of_scan ? "It reaches the end of the scan, so part of it may be missing" : null}>{s.volume_ml != null ? volume(s) : slices(s.slices)}</small></button>
              <Eye on={s.on} label={s.name} flip={() => act("series.structure", { source, number: s.number, on: !s.on })} />
            {:else}<span class="facts">{s.name}: not on this scan</span>{/if}
          </li>
        {/each}
      </ul>
      {/if}
      {#if !m.here}<p class="facts">These are on another series of this study.</p>{/if}
      {#if m.off_slices}<p class="facts">Part of this lies between the scan's slices and isn't shown.</p>{/if}
    {:else if m?.status === "empty"}
      <p class="facts">Nothing is outlined in it.</p>
    {:else if m?.status === "failed"}
      <p class="facts" role="alert">These outlines could not be shown: {m.error}</p>
      <button class="add" onclick={again}><Icon name="undo" size={15} />Try again</button>
    {:else}<p class="facts" role="status">Loading the outlines…</p>{/if}
  </div>
{/each}
{#if elsewhere}<p class="facts">{elsewhere} more on scans that aren't open here.</p>{/if}
{#if leftOut}<p class="facts">{leftOut} more are stored, but are too many to show at once.</p>{/if}
