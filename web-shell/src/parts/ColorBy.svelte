<script>
  // Colour the cells by a gene that was counted in them (a Xenium run): find
  // it, choose it, and read the scale. The viewer fetches only that gene's
  // counts, so any of a few thousand is a moment away on a phone too.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys } from "../lib/shell.svelte.js";
  import { publicSite } from "../lib/session.svelte.js";
  let { done = () => {} } = $props();

  const s = $derived(viewer.page?.slide);
  const genes = $derived(s?.genes ?? 0);
  const by = $derived(s?.color_by ?? null);
  const name = $derived(by?.column.replace(/^Gene: /, ""));
  // From afar the colours are averages, on a scale of their own.
  const afar = $derived(s?.color_afar ?? null);
  const counts = $derived(/^(Gene|Control): /.test(by?.column ?? ""));
  let find = $state("");
  let found = $state([]);
  let reading = $state(null);
  $effect(() => {
    keys.slide;
    find = "";
    reading = null;
  });
  $effect(() => {
    const search = find.trim();
    if (!genes) return void (found = []);
    let gone = false;
    run("genes.list", { search, limit: 8 })
      .then((r) => gone || (found = r.found))
      .catch(() => gone || (found = []));
    return () => (gone = true);
  });
  async function choose(gene) {
    reading = gene;
    const ok = await act("detections.color-by", { by: gene });
    if (reading === gene) reading = null;
    if (!ok) return;
    find = "";
    // On a phone the panel covers the slide that just got its colours.
    if (gene !== "class") done();
  }
  function enter(e) {
    if (e.key === "Enter" && find.trim() && found.length) choose(found[0].id);
  }
  const text = (v) => (Number.isInteger(v) ? v.toLocaleString() : Number(v.toPrecision(3)).toString());
</script>
{#if genes}
  <section class="colorby" aria-label="Colour cells by a gene">
    {#if by}
      <div class="line"><span class="grow">Coloured by <b>{name}</b></span><button class="quiet" onclick={() => choose("class")}>Clear</button></div>
      <i class="ramp" aria-hidden="true"></i>
      <div class="ends"><small>{text(afar ? 0 : by.min)}</small><small>{afar ? Number(afar.toPrecision(2)).toLocaleString() : text(by.max)} or more</small></div>
      <p class="facts">{!counts ? "Grey: no value." : afar ? "Average transcripts per cell in each place. Zoom in for single cells." : "Transcripts per cell, not normalised. A dark cell is not proof that the gene is off."}</p>
    {/if}
    <input type="search" bind:value={find} onkeydown={enter} placeholder="Colour cells by a gene" aria-label="Find a gene to colour the cells by" autocomplete="off" autocapitalize="off" spellcheck="false" />
    <p class="facts" role="status">{reading && reading !== "class" ? "Reading its counts…" : find.trim() ? (found.length ? "" : `None of the ${genes.toLocaleString()} genes of this panel has that in its name. Try the symbol of the gene.`) : `Most found of ${genes.toLocaleString()} genes:`}</p>
    <div class="chips" role="group" aria-label="Genes">
      {#each found as g (g.id)}<button aria-pressed={name === g.name} disabled={!!reading} title="{g.id}: {g.total.toLocaleString()} transcripts in {g.cells.toLocaleString()} cells" onclick={() => choose(g.id)}>{g.name}</button>{/each}
    </div>
    {#if publicSite()}<p class="facts"><a href="/docs/xenium.html#what-the-colours-mean" target="_blank" rel="noopener">What the colours and counts mean</a></p>{/if}
  </section>
{/if}
