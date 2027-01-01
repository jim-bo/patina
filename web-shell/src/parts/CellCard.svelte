<script>
  // The cell picked on the slide: its class and what was measured in it, the
  // one the cells are coloured by first.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, areTiles, cellsWord, classColor, columnName, keys } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  const FEW = 6;
  const s = $derived(viewer.page?.slide);
  const cell = $derived(s?.cell ?? null);
  const by = $derived(s?.color_by?.column ?? null);
  // With several genes in colour, each with its own.
  const together = $derived(s?.color_by?.with?.length ? [s.color_by, ...s.color_by.with] : []);
  const shown = $derived(together.length ? together.map((g) => g.column) : by ? [by] : []);
  const dot = (n) => {
    const g = together.find((g) => g.column === n);
    return g && `rgb(${s.gene_colors[g.color % s.gene_colors.length]})`;
  };
  let row = $state(null);
  $effect(() => {
    keys.cells;
    shown;
    const index = cell;
    if (index == null) return void (row = null);
    if (row?.index !== index) row = null;
    let gone = false;
    run("detections.table", { offset: index, limit: 1 })
      .then((r) => gone || (row = r.rows?.[0] ?? null))
      .catch(() => gone || (row = null));
    return () => (gone = true);
  });
  const isCountCol = (n) => n === "Transcripts" || /^(Gene|Control): /.test(n);
  const values = $derived.by(() => {
    const all = Object.entries(row?.measurements ?? {}).filter(([n, v]) => v != null || isCountCol(n));
    const first = shown.flatMap((c) => all.filter(([n]) => n === c));
    return [...first, ...all.filter(([n]) => !shown.includes(n))];
  });
  const name = (n) => n.match(/^(?:Gene|Control): (.+)$/)?.[1] ?? columnName(n);
  const number = (n, v) => {
    if (v == null) return "no counts";
    const text = Number.isInteger(v) ? v.toLocaleString() : Math.abs(v) >= 100 ? Math.round(v).toLocaleString() : String(Number(v.toPrecision(3)));
    return /^(Gene|Control): /.test(n) ? `${text} ${v === 1 ? "transcript" : "transcripts"}` : text;
  };
</script>
{#snippet list(some)}
  <dl class="cellvalues">{#each some as [n, v] (n)}<div class={{ first: shown.includes(n) }}><dt>{#if dot(n)}<i class="dot" style:background={dot(n)}></i> {/if}{name(n)}</dt><dd>{number(n, v)}</dd></div>{/each}</dl>
{/snippet}
{#if cell != null}
  <section aria-label="Selected {cellsWord(1)}">
    <div class="line"><h3 class="grow">{areTiles() ? "Tile" : "Cell"} {(cell + 1).toLocaleString()}</h3><button class="icon" aria-label="Close" title="Close" onclick={() => act("selection.clear")}><Icon name="close" /></button></div>
    {#if row && row.index === cell}
      {#if row.class}<p class="facts"><i class="dot" style:background={classColor(row.class)}></i> {row.class}</p>{/if}
      {@render list(values.slice(0, FEW))}
      {#if values.length > FEW}<details class="fold-sec"><summary>All {values.length} measurements</summary>{@render list(values.slice(FEW))}</details>{/if}
      {#if !values.length}<p class="facts">Nothing was measured in this {cellsWord(1)}.</p>{/if}
    {/if}
  </section>
{/if}
