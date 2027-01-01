<script>
  // Filters with counts: a column beside the list on a wide screen, and a
  // sheet behind a button on a phone. `groups`: { key, label, note?,
  // alone?, options: [[value, count, all?]] }, `alone` to offer a single value; `picked`: { key: [values] }.
  let { groups, picked, result, onpick, onclear } = $props();

  const SHORT = 8;
  let sheet = $state();
  let whole = $state({});
  /// What is picked shows in the short list too, wherever it comes.
  const offered = (g) => (whole[g.key] ? g.options : g.options.filter(([v], i) => i < SHORT || picked[g.key]?.includes(v)));
  const chosen = $derived(Object.entries(picked).flatMap(([key, values]) => values.map((value) => ({ key, value }))));
  const shown = $derived(groups.filter((g) => g.options.length > (g.alone ? 0 : 1) || picked[g.key]?.length));
</script>

{#snippet body()}
  {#each shown as g (g.key)}
    <fieldset>
      <legend>{g.label}</legend>
      {#if g.note}<p class="muted small">{g.note}</p>{/if}
      <div class="chips">
        {#each offered(g) as [value, count, all = count] (value)}
          <button type="button" class="chip" aria-pressed={!!picked[g.key]?.includes(value)} onclick={() => onpick(g.key, value)}>
            {value} <span class="count" style:min-width="{all.toLocaleString().length}ch">{count.toLocaleString()}</span>
          </button>
        {/each}
        {#if g.options.length > SHORT}
          <button type="button" class="chip more" aria-expanded={!!whole[g.key]} onclick={() => (whole[g.key] = !whole[g.key])}>
            {whole[g.key] ? "Show fewer" : `Show all ${g.options.length}`}
          </button>
        {/if}
      </div>
    </fieldset>
  {/each}
{/snippet}

{#if shown.length}
  <aside class="filters" aria-label="Filters">{@render body()}</aside>
{/if}
<!-- Stays when nothing fits what is typed, so the box below doesn't move. -->
{#if groups.length}
  <div class="narrow-bar">
    <button type="button" class="open" disabled={!shown.length} onclick={() => sheet.showModal()}>Filters{chosen.length ? ` (${chosen.length})` : ""}</button>
  </div>
{/if}
{#if chosen.length}
  <ul class="chosen" aria-label="Filters in use">
    {#each chosen as c (c.key + c.value)}
      <li><button type="button" class="chip" aria-label={`Remove ${c.value}`} onclick={() => onpick(c.key, c.value)}>{c.value} <span aria-hidden="true">×</span></button></li>
    {/each}
    <li><button type="button" class="chip more" onclick={onclear}>Clear all</button></li>
  </ul>
{/if}

<!-- A tap on the backdrop lands on the dialog itself. -->
<dialog bind:this={sheet} aria-label="Filters" onclick={(e) => e.target === sheet && sheet.close()}>
  <div class="sheet-body">{@render body()}</div>
  <footer>
    <button type="button" disabled={!chosen.length} onclick={onclear}>Clear all</button>
    <button type="button" class="primary" onclick={() => sheet.close()}>Show {result}</button>
  </footer>
</dialog>

<style>
  fieldset { border: 0; padding: 0; margin: 0 0 20px; min-width: 0; }
  legend { padding: 0; margin-bottom: 8px; font-weight: 600; }
  fieldset p { margin: -4px 0 8px; }
  .chips, .chosen { display: flex; flex-wrap: wrap; gap: 8px; }
  .chip { border-radius: 999px; padding: 5px 12px; white-space: normal; text-align: left; }
  /* As wide as its largest count, so that a pick moves no other choice. */
  .chip .count { display: inline-block; text-align: right; font-variant-numeric: tabular-nums; color: var(--muted); font-size: 13px; }
  .chip[aria-pressed="true"] .count { color: inherit; }
  .more { background: transparent; }
  .chosen { list-style: none; padding: 0; margin: 0 0 16px; }
  .narrow-bar { display: none; }
  dialog { color: var(--text); background: var(--panel); border: 1px solid var(--line); border-radius: 16px 16px 0 0; padding: 0;
    width: 100%; max-width: 100%; max-height: 85dvh; margin: auto 0 0; overflow: hidden; }
  dialog[open] { display: flex; flex-direction: column; }
  dialog::backdrop { background: #000a; }
  .sheet-body { overflow: auto; overscroll-behavior: contain; padding: 20px 16px 0; }
  footer { display: flex; gap: 12px; padding: 12px 16px max(12px, env(safe-area-inset-bottom)); border-top: 1px solid var(--line); }
  footer button { min-height: 44px; }
  footer .primary { flex: 1; }
  .open:disabled { opacity: 0.45; cursor: default; }
  footer button:disabled { cursor: default; }
  @media (max-width: 899px) {
    .filters { display: none; }
    .narrow-bar { display: block; margin-bottom: 12px; }
    .open { width: 100%; min-height: 44px; }
    .chip { min-height: 40px; }
    .chosen { flex-wrap: nowrap; overflow-x: auto; margin-inline: -16px; padding-inline: 16px; scrollbar-width: none; }
    .chosen li { flex: none; }
  }
</style>
