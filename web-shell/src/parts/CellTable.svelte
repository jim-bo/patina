<script>
  // The measurement table, a page at a time, three columns of your choice.
  // Click a row to select that cell and go to it.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { ui, act, cellsWord, classColor, columnName, keys } from "../lib/shell.svelte.js";
  import { untrack } from "svelte";

  const s = $derived(viewer.page?.slide);
  const measurements = $derived(ui.summary?.measurements ?? []);
  const PAGE = 50;
  let offset = $state(0);
  let columns = $state([]);
  let table = $state(null);
  let open = $state(false);
  $effect(() => {
    if (!columns.length && measurements.length) columns = measurements.slice(0, 3).map((m) => m.name);
  });
  $effect(() => {
    keys.slide;
    offset = 0;
  });
  // The row of a cell picked on the slide is on the page shown.
  const cell = $derived(s?.cell ?? null);
  $effect(() => {
    if (cell != null) offset = Math.floor(cell / PAGE) * PAGE;
  });
  $effect(() => {
    keys.cells;
    const cols = $state.snapshot(columns), off = offset;
    if (!open || !untrack(() => s?.detections)) return;
    run("detections.table", { offset: off, limit: PAGE, columns: cols }).then((r) => (table = r)).catch(() => (table = null));
  });
  const setColumn = (i, name) => { const c = [...columns]; c[i] = name; columns = c; };
  const selectCell = (row) => act("detections.select", { index: row.index, center: true });
  const isCountCol = (c) => c === "Transcripts" || /^(Gene|Control): /.test(c);
  const num = (x, c) => (x == null ? (isCountCol(c) ? "no counts" : "") : Number.isInteger(x) || Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
</script>
<details class="fold-sec" bind:open>
  <summary>Table <small>{(s?.detections ?? 0).toLocaleString()} rows</small></summary>
  {#if measurements.length}
    <div class="cols">
      {#each [0, 1, 2] as i}
        <select aria-label={`Column ${i + 1}`} value={columns[i] ?? ""} onchange={(e) => setColumn(i, e.currentTarget.value)}>
          {#each measurements as m (m.name)}<option value={m.name}>{columnName(m.name)}</option>{/each}
        </select>
      {/each}
    </div>
  {/if}
  {#if table}
    <div class="table-wrap">
      <table class="cells">
        <thead><tr><th scope="col">#</th><th scope="col">Class</th>{#each columns as c}<th scope="col" title={c.replace("^2", "²")}>{columnName(c)}</th>{/each}</tr></thead>
        <tbody>
          {#each table.rows as row (row.index)}
            <tr class={{ current: s?.cell === row.index }} onclick={() => selectCell(row)}>
              <td><button class="link" aria-label={`Go to ${cellsWord(1)} ${row.index + 1}`} onclick={(e) => { e.stopPropagation(); selectCell(row); }}>{row.index + 1}</button></td>
              <td><i class="dot" style:background={classColor(row.class)}></i> {row.class ?? "–"}</td>
              {#each columns as c}<td class="num">{num(row.measurements?.[c], c)}</td>{/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="line pager">
      <button class="quiet" disabled={offset === 0} onclick={() => (offset = Math.max(0, offset - PAGE))}>Previous</button>
      <small class="grow">{(offset + 1).toLocaleString()}–{Math.min(offset + PAGE, table.total).toLocaleString()} of {table.total.toLocaleString()}</small>
      <button class="quiet" disabled={offset + PAGE >= table.total} onclick={() => (offset += PAGE)}>Next</button>
    </div>
  {/if}
</details>
