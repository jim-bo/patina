<script>
  // Colour the cells by a gene that was counted in them (a Xenium or Visium HD
  // run): find it, choose it, and read the scale. The viewer fetches only that
  // gene's counts, so any of thousands is a moment away on a phone too.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  import { publicSite } from "../lib/session.svelte.js";
  import { tick } from "svelte";
  let { done = () => {} } = $props();

  const s = $derived(viewer.page?.slide);
  const genes = $derived(s?.genes ?? 0);
  const brightfield = $derived(!(s?.display?.channels?.length));
  const whole = $derived(genes >= 10000);
  const by = $derived(s?.color_by ?? null);
  const bare = (column) => column.replace(/^Gene: /, "");
  const name = $derived(by ? bare(by.column) : null);
  // Several genes at once, each in its own colour.
  const MOST = 5;
  const all = $derived(by ? [by, ...(by.with ?? [])] : []);
  const together = $derived(all.length > 1);
  let several = $state(false);
  const many = $derived(together || several);
  const colour = (g) => `rgb(${s.gene_colors[g.color % s.gene_colors.length]})`;
  const top = (g, i) => (afar ? Number((s.colors_afar[i] ?? 0).toPrecision(2)).toLocaleString() : text(g.max));
  // From afar the colours are averages, on a scale of their own.
  const afar = $derived(s?.color_afar ?? null);
  const counts = $derived(/^(Gene|Control): /.test(by?.column ?? ""));
  const singleNote = $derived(
    !counts
      ? "Grey: no value."
      : afar
        ? "Average transcripts per cell in each place. Zoom in for single cells."
        : brightfield
          ? whole
            ? "Transcripts per cell, not normalised. Most genes are zero in most cells. Outline only: 0. Grey: not counted."
            : "Transcripts per cell, not normalised. Outline only: 0. Grey: not counted."
          : "Transcripts per cell, not normalised. A dark cell is not proof that the gene is off.",
  );
  const togetherNote = $derived(
    afar
      ? "Average transcripts per cell that give the full colour. Few cells with much and many with little look alike from here: zoom in for single cells."
      : brightfield
        ? "Transcripts per cell that give the full colour, set for each gene by itself. Fewer are fainter, and a cell with several genes mixes their colours. Outline only: 0. Grey: not counted."
        : "Transcripts per cell that give the full colour, set for each gene by itself. Fewer are fainter, and a cell with several genes mixes their colours. A dark cell is not proof that a gene is off.",
  );
  let chips = $state();
  let find = $state("");
  let found = $state([]);
  let reading = $state(null);
  $effect(() => {
    keys.slide;
    find = "";
    reading = null;
    several = false;
    every = false;
    set = [];
  });
  $effect(() => {
    const search = find.trim();
    if (!genes) return void (found = []);
    let gone = false;
    run("genes.list", { search, limit: 8 })
      .then(async (r) => {
        if (gone) return;
        found = r.found;
        await tick();
        // On a phone the results would be under the bottom bar.
        if (search) chips?.scrollIntoView({ block: "nearest" });
      })
      .catch(() => gone || (found = []));
    return () => (gone = true);
  });
  // Sets of genes to see together, from the run's paper and from others.
  // Typing finds sets of any study too, by gene, name or cancer.
  let sets = $state([]);
  let set_shown = $state(null);
  let every = $state(false);
  const FEW = 8;
  let setText = $state();
  let justChosen = false;
  const colours = $derived(all.map((g) => g.column).join());
  $effect(() => {
    const search = find.trim();
    colours;
    if (!genes) return void ((sets = []), (set_shown = null));
    let gone = false;
    run("genes.sets", { search })
      .then((r) => gone || ((sets = r.sets), (set_shown = r.shown)))
      .then(async () => {
        // What the colours stand for is above the button that was pressed.
        if (gone || !justChosen || !set_shown) return;
        justChosen = false;
        await tick();
        setText?.scrollIntoView({ block: "center" });
      })
      .catch(() => gone || ((sets = []), (set_shown = null)));
    return () => (gone = true);
  });
  // The ones on show, under what they have in common.
  const groups = $derived.by(() => {
    const out = [];
    for (const s of every ? sets : sets.slice(0, FEW)) {
      if (out.at(-1)?.heading !== s.heading) out.push({ heading: s.heading, sets: [] });
      out.at(-1).sets.push(s);
    }
    return out;
  });
  const isShown = (s) => s.name === set_shown?.name && s.url === set_shown?.url;
  async function chooseSet(s) {
    reading = s.name;
    justChosen = true;
    const ok = await act("detections.color-by", s.show);
    reading = null;
    if (ok) find = "";
  }
  async function show(genes, wait) {
    const [first, ...rest] = genes;
    reading = wait ?? "class";
    const ok = await act("detections.color-by", { by: first ?? "class", with: rest });
    reading = null;
    if (ok) find = "";
    return ok;
  }
  async function choose(gene) {
    if (many) {
      const now = all.map((g) => g.column).filter((c) => /^(Gene|Control): /.test(c));
      if (now.length >= MOST) return;
      // More are likely to follow, so the panel stays.
      return void show([...now, gene], gene);
    }
    // On a phone the panel covers the slide that just got its colours.
    if (await show([gene], gene)) done();
  }
  const drop = (g) => show(all.filter((o) => o !== g).map((o) => o.column));
  // The set that One gene was chosen over, to come back to.
  let set = [];
  function mode(on) {
    several = on;
    if (!on && together) {
      set = all.map((g) => g.column);
      show([by.column]);
    } else if (on && set.length) {
      show(set);
      set = [];
    }
  }
  function enter(e) {
    if (e.key === "Enter" && find.trim() && found.length) choose(found[0].id);
  }
  const text = (v) => (Number.isInteger(v) ? v.toLocaleString() : Number(v.toPrecision(3)).toString());
</script>
{#if genes}
  <section class="colorby" aria-label="Colour cells by a gene">
    <div class="seg" role="group" aria-label="How many genes to show">
      <button aria-pressed={!many} disabled={!!reading} onclick={() => mode(false)}>One gene</button>
      <button aria-pressed={many} disabled={!!reading} onclick={() => mode(true)}>Several in colour</button>
    </div>
    {#if together}
      <ul class="genes" aria-label="Genes in colour">
        {#each all as g, i (g.column)}<li><i class="dot" style:background={colour(g)}></i><b class="grow">{bare(g.column)}</b><small>full at {top(g, i)}</small><button class="icon" aria-label="Take away {bare(g.column)}" title="Take away {bare(g.column)}" disabled={!!reading} onclick={() => drop(g)}><Icon name="close" size={14} /></button></li>{/each}
      </ul>
      {#if set_shown}
        <p class="facts" role="status" bind:this={setText}><b>{set_shown.name}</b>: {set_shown.about}.{set_shown.lacks ? ` ${set_shown.lacks}.` : ""} {set_shown.found}. <a href={set_shown.url} target="_blank" rel="noopener">{set_shown.source}</a></p>
      {/if}
    {:else if by?.groups?.length}
      <div class="line"><span class="grow">Coloured by <b>neighbourhood group</b></span><button class="quiet" onclick={() => show([])}>Clear</button></div>
    {:else if by}
      <div class="line"><span class="grow">Coloured by <b>{name}</b></span><button class="quiet" onclick={() => show([])}>Clear</button></div>
      <i class="ramp" aria-hidden="true"></i>
      <div class="ends"><small>{text(afar ? 0 : by.min)}</small><small>{afar ? Number(afar.toPrecision(2)).toLocaleString() : text(by.max)} or more</small></div>
      <p class="facts">{singleNote}</p>
    {/if}
    <input type="search" bind:value={find} onkeydown={enter} placeholder={many && by ? "Add a gene" : "Colour cells by a gene"} aria-label="Find a gene to colour the cells by" autocomplete="off" autocapitalize="off" spellcheck="false" />
    {#if find.trim()}{@render geneList()}{@render setList()}{:else}{@render setList()}{@render geneList()}{/if}
    {#if together}<p class="facts">{togetherNote}</p>{/if}
    {#if publicSite()}<p class="facts"><a href={brightfield ? "/docs/visium-hd.html#what-the-colours-mean" : "/docs/xenium.html#what-the-colours-mean"} target="_blank" rel="noopener">What the colours and counts mean</a></p>{/if}
  </section>
{/if}

{#snippet geneList()}
    <p class="facts" role="status">{reading && reading !== "class" ? "Reading its counts…" : all.length >= MOST ? `${MOST} genes at most. Take one away to add another.` : many && all.length < 2 && !find.trim() ? "Add up to 5 genes. Each gets a colour of its own:" : find.trim() ? (found.length ? "" : `None of the ${genes.toLocaleString()} genes of this ${whole ? "run" : "panel"} has that in its name. Try the symbol of the gene.`) : `Most found of ${genes.toLocaleString()} genes:`}</p>
    <div class="chips" role="group" aria-label="Genes" bind:this={chips}>
      {#each found as g (g.id)}<button aria-pressed={all.some((o) => bare(o.column) === g.name)} disabled={!!reading || (many && (all.length >= MOST || all.some((o) => bare(o.column) === g.name)))} title="{g.id}: {g.total.toLocaleString()} transcripts in {g.cells.toLocaleString()} cells" onclick={() => choose(g.id)}>{g.name}</button>{/each}
    </div>
{/snippet}

{#snippet setList()}
    {#if sets.length}
      <div class="sets" role="group" aria-label="Gene sets">
        <b>Gene sets from papers</b>
        {#each groups as g (g.heading)}
          <small>{g.heading}</small>
          <div class="chips">
            {#each g.sets as s (s.url + s.name)}<button aria-pressed={isShown(s)} disabled={!!reading} title="{s.genes.map((g) => g.gene).join(", ")}. {s.about}.{s.lacks ? ` ${s.lacks}.` : ""} {s.source}" onclick={() => chooseSet(s)}>{s.name}</button>{/each}
          </div>
        {/each}
        {#if sets.length > FEW}<button class="quiet" aria-expanded={every} onclick={() => (every = !every)}>{every ? "Show fewer" : `Show all ${sets.length} sets`}</button>{/if}
      </div>
    {/if}
{/snippet}
