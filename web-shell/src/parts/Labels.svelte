<script>
  // What a dataset's published labels mean: for each layer the catalog
  // brought, its classes, and behind each the name it was published under,
  // its meaning, its standard term and the sources. Opens on a tap, so it
  // works where there is nothing to hover with.
  import { run } from "../lib/viewer.svelte.js";
  import { ui, keys } from "../lib/shell.svelte.js";
  let layers = $state([]);
  $effect(() => {
    keys.cells;
    ui.features;
    if (!keys.slide) return void (layers = []);
    let gone = false;
    run("layers.list").then((r) => gone || (layers = (r.layers ?? []).map(known).filter((l) => l.rows.length))).catch(() => gone || (layers = []));
    return () => (gone = true);
  });
  // A layer's classes that have something said about them. Cells without
  // classes are one row: what every one of them is.
  function known(l) {
    const rows = l.classes.filter((c) => c.published.length).map((c) => ({ ...c, cards: c.published }));
    if (l.each) rows.push({ name: "", label: l.each.label, color: l.classes[0]?.color ?? l.color, count: l.count, cards: [l.each] });
    return { ...l, rows };
  }
  const rgb = (c) => (Array.isArray(c) ? `rgb(${c.join(",")})` : "#a8aab2");
</script>
{#each layers as l (l.id)}
  <section class="labels" aria-label={l.title}>
    <h3>{l.title}</h3>
    {#if l.made_by}<p class="facts">{l.made_by}.{l.method ? ` ${l.method}.` : ""}</p>{/if}
    {#if l.description}
      <details>
        <summary><span>About these</span></summary>
        <p>{l.description}</p>
        {#if l.citation}<p class="facts">{l.citation}{l.licence ? ` (${l.licence})` : ""}</p>{/if}
      </details>
    {/if}
    {#each l.rows as c (c.name)}
      <details>
        <summary title={c.cards.map((k) => k.lines.join("\n")).join("\n\n")}><i class="dot" style:background={rgb(c.color)}></i><span>{c.label}</span><small>{c.count.toLocaleString()}</small></summary>
        {#each c.cards as k (k.published)}
          <p>{k.meaning}</p>
          <p class="facts">{#if k.published}Published as “{k.published}” ({k.count.toLocaleString()}).{" "}{/if}{k.marks}.</p>
          {#if k.standard}<p class="facts">Standard term: <a href={k.url} target="_blank" rel="noreferrer">{k.standard}</a></p>{/if}
          <p class="facts">{k.sources.length > 1 ? "Sources" : "Source"}: {#each k.sources as s, i (s.text)}{i ? "; " : ""}<a href={s.url} target="_blank" rel="noreferrer">{s.text}</a>{/each}</p>
        {/each}
      </details>
    {/each}
  </section>
{/each}
