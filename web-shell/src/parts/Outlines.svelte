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
  let { published = null, asked = [], ask = () => {}, done = () => {} } = $props();

  /// A file with more structures than this is listed folded.
  const FOLDED = 8;
  let unfolded = $state({});
  const read = $derived(viewer.page?.series?.outlines ?? []);
  const shown = $derived(
    published
      ? published.map((o) => ({ ...o, mask: read.find((x) => x.source === o.source) }))
      : read.filter((m) => m.stored && m.status !== "elsewhere").map((m) => ({ source: m.source, mask: m })),
  );
  // Those a program made and nobody checked stand apart, and are read when
  // asked for.
  const people = $derived(shown.filter((o) => !o.software));
  const software = $derived(shown.filter((o) => o.software));
  /// Whether the file before says the same of itself: it is said once.
  const same = (a, b) => a && ["set", "by", "made", "note", "doi"].every((k) => a[k] === b[k]);
  const made = ({ made: m }) => (m ? m[0].toUpperCase() + m.slice(1) : "The publisher doesn't say how these were made");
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

{#snippet structures(source, m, label)}
  <ul class="anns" aria-label={label}>
    {#each m.structures as s (s.number)}
      <li class="line">
        {#if s.slices}
          <button title="Go to the slice that shows most of it" onclick={() => go(source, s.number)}><i class="dot" style:background={s.color}></i><span>{s.name}</span><small title={s.reaches_end_of_scan ? "It reaches the end of the scan, so part of it may be missing" : null}>{s.volume_ml != null ? volume(s) : slices(s.slices)}</small></button>
          <Eye on={s.on} label={s.name} flip={() => act("series.structure", { source, number: s.number, on: !s.on })} />
        {:else}<span class="facts">{s.name}: not on this scan</span>{/if}
      </li>
    {/each}
  </ul>
{/snippet}
{#snippet state(source, m, label)}
  {#if m?.status === "ready"}
    {#if m.structures.length > FOLDED}
      <button class="fold" aria-expanded={!!unfolded[source]} onclick={() => (unfolded[source] = !unfolded[source])}><Icon name={unfolded[source] ? "down" : "right"} size={14} />{m.structures.length} structures</button>
    {/if}
    {#if m.structures.length <= FOLDED || unfolded[source]}{@render structures(source, m, label)}{/if}
    {#if !m.here}<p class="facts">These are on another series of this study.</p>{/if}
    {#if m.off_slices}<p class="facts">Part of this lies between the scan's slices and isn't shown.</p>{/if}
  {:else if m?.status === "empty"}
    <p class="facts">Nothing is outlined in it.</p>
  {:else if m?.status === "failed"}
    <p class="facts" role="alert">These outlines could not be shown: {m.error}</p>
    <button class="add" onclick={again}><Icon name="undo" size={15} />Try again</button>
  {:else}<p class="facts" role="status">Loading the outlines…</p>{/if}
{/snippet}
{#snippet from(o)}{o.by ? `Published by ${o.by}` : `From ${o.set}`} (<a href="https://doi.org/{o.doi}" target="_blank" rel="noopener">source</a>, {o.licence}).{o.note ? ` ${o.note}` : ""}{/snippet}

{#each people as { source, mask: m, ...o }, i (source)}
  <div class="published">
    {#if published}
      {#if !same(people[i - 1], o)}<p class="facts">{made(o)}. {@render from(o)}</p>{/if}
    {:else}
      {@const title = m.title || "Untitled"}
      <div class="line">
        <p class="facts"><b>{title}</b><br />{m.how ?? ""}{m.by_patina ? " Nobody has checked these outlines or volumes." : ""}</p>
        {#if m.structures}
          {@const any = m.structures.some((s) => s.on)}
          <Eye on={any} label={`all of ${title}`} flip={() => act("series.structure", { source, on: !any })} />
        {/if}
      </div>
    {/if}
    {@render state(source, m, published ? "Published outlines" : m.title || "Outlines stored with the scan")}
  </div>
{/each}
{#if software.length}
  <h4>Made by software</h4>
  <p class="facts">Nobody drew or corrected these. Pick one to see it: its lines are dashed.</p>
  {#each software as { source, mask: m, ...o }, i (source)}
    {@const on = asked.includes(source)}
    <div class="published">
      {#if !same(software[i - 1], o)}<p class="facts">{@render from(o)}</p>{/if}
      <div class="line"><span>{o.title}</span><Eye {on} label={o.title} flip={() => ask(source, !on)} /></div>
      {#if on}{@render state(source, m, o.title)}{/if}
    </div>
  {/each}
{/if}
{#if elsewhere}<p class="facts">{elsewhere} more on scans that aren't open here.</p>{/if}
{#if leftOut}<p class="facts">{leftOut} more are stored, but are too many to show at once.</p>{/if}
