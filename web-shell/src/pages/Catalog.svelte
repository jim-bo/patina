<script module>
  /// Where a list was left for one of its slides: its address, the slide, how
  /// far down the window that was, and how many slides were shown.
  let leftAt = null;
</script>

<script>
  // The data catalog on a view-only site: its datasets, and a dataset's
  // slides page by page, both with filters. Plain HTML from static lists;
  // opening a slide starts the viewer.
  import { tick as drawn, untrack } from "svelte";
  import { route, href, replaceQuery } from "../lib/router.svelte.js";
  import { catalog, loadCatalog, list, allSlides, cover, KIND as SCANS } from "../lib/catalog.svelte.js";
  import { filtered, counted, carried, readPicked, writePicked } from "../lib/facets.js";
  import { hasOwn, publicSite } from "../lib/session.svelte.js";
  import { AT_ONCE } from "../lib/projects.svelte.js";
  import { add, fill, filling } from "../lib/adding.svelte.js";
  import { HERE, NEEDS, size } from "../lib/elsewhere.js";
  import AddTo from "../parts/AddTo.svelte";
  import Elsewhere from "../parts/Elsewhere.svelte";
  import Filters from "../parts/Filters.svelte";

  const SHOWN = 60;
  const n = (x) => x.toLocaleString();
  const count = (x, one) => `${n(x)} ${x === 1 ? one : `${one}s`}`;

  $effect(() => { loadCatalog(); });
  const data = $derived(catalog.data);
  const dataset = $derived(data?.datasets.find((d) => d.id === route.dataset));
  // One whose slides open only in the desktop app.
  const away = $derived(data?.elsewhere?.find((d) => d.id === route.dataset));

  // ---- the filters, kept in the address ----
  const TYPES = { brightfield: "Brightfield", multiplex: "Multiplex", "spatial transcriptomics": "Spatial transcriptomics", "electron microscopy": "Electron microscopy" };
  const MARKS = { "region-annotations": "Outlined regions", masks: "Masks", "slide-labels": "Slide-level labels", "gene-counts": "Cells and genes" };
  const DRAWN = "Outlines are drawn on the slides that have them. Masks and slide-level labels are only in the published dataset.";
  const DATASET_GROUPS = $derived([
    { key: "where", label: "Where its slides open" },
    { key: "type", label: "Slide type" },
    { key: "scans", label: "Scans of the same patients", note: hasOwn() ? "Most CT, MRI and PET scans can go in a project of yours with the slides." : "In the dataset, but not shown in this catalog." },
    { key: "marks", label: "Annotations", note: DRAWN },
    { key: "stain", label: "Stain" },
    { key: "organ", label: "Organ" },
  ]);
  /// Scans can be added to one's own project; a visitor can do nothing with them.
  const withScans = $derived(hasOwn() && !!dataset?.scans?.length);
  const SLIDE_GROUPS = $derived([
    ...(withScans ? [{ key: "scans", label: "Scans of the same patient" }] : []),
    { key: "marks", label: "Annotations" },
    { key: "stain", label: "Stain" },
    { key: "organ", label: "Organ" },
  ]);
  const said = (kinds) => kinds.map((k) => SCANS[k] ?? k);
  const all = (words, type = "conjunction") => new Intl.ListFormat("en-GB", { type }).format(words);
  const groups = $derived(route.dataset ? SLIDE_GROUPS : DATASET_GROUPS);
  const keys = $derived(groups.map((g) => g.key));
  const picked = $derived.by(() => {
    const p = readPicked(route.query, keys);
    // Links made while the filter still said MR.
    if (p.scans) p.scans = [...new Set(p.scans.map((v) => SCANS[v] ?? v))];
    return p;
  });
  // What is typed, ahead of the address by a keystroke at most.
  let words = $state("");
  $effect(() => {
    const q = new URLSearchParams(route.query).get("q") ?? "";
    untrack(() => { if (q.trim() !== words.trim()) words = q; });
  });
  const filtering = $derived(!!words.trim() || keys.some((k) => picked[k].length));
  function pick(key, value) {
    const has = picked[key].includes(value);
    replaceQuery(writePicked(words, { ...picked, [key]: has ? picked[key].filter((v) => v !== value) : [...picked[key], value] }));
  }
  const clear = () => replaceQuery(writePicked(words, {}));
  const typed = () => replaceQuery(writePicked(words, picked));

  // ---- the datasets ----
  let sort = $state("name");
  const items = $derived([...(data?.datasets ?? []), ...(data?.elsewhere ?? [])].map((d) => ({
    d,
    text: [d.id, d.title, d.description, ...d.organs, ...d.stains, ...(d.targets ?? []), ...(d.methods.includes("IHC") ? ["immunohistochemistry"] : [])].join(" "),
    has: {
      where: [NEEDS[d.needs] ?? HERE],
      type: d.modalities.map((m) => TYPES[m]).filter(Boolean),
      scans: d.modalities.map((m) => SCANS[m]).filter(Boolean),
      marks: d.contents.map((c) => MARKS[c]).filter(Boolean),
      stain: d.methods,
      organ: d.organs,
    },
  })));
  const datasets = $derived(
    (route.dataset ? [] : filtered(items, words, picked)).sort((a, b) => (sort === "slides" && b.d.slides - a.d.slides) || a.d.title.localeCompare(b.d.title)),
  );

  // Those that open here come first, on their own.
  const lists = $derived([datasets.filter(({ d }) => !d.needs), datasets.filter(({ d }) => d.needs)]);

  // ---- a dataset's slides ----
  let slides = $state(null);
  let everything = $state.raw(null);
  let values = $state.raw({});
  let error = $state(null);
  let most = $state(SHOWN);

  // One page of it.
  $effect(() => {
    const [d, page] = [route.dataset, route.page];
    slides = null;
    error = null;
    if (!d || !dataset) return;
    list(`${d}/${page - 1}.json`)
      .then((s) => { if (route.dataset === d && route.page === page) slides = s; })
      .catch(() => (error = "This page of the catalog could not be read."));
  });
  $effect(() => {
    const d = route.dataset;
    everything = null;
    values = {};
    if (d && dataset) list(`${d}/facets.json`).then((f) => { if (route.dataset === d) values = { ...f, scans: (f.scans ?? []).map(([k, count]) => [said([k])[0], count]) }; }).catch(() => {});
  });
  // The whole list is read only once something filters it.
  $effect(() => {
    const d = route.dataset;
    if (!dataset || !filtering || everything) return;
    allSlides(d)
      .then((all) => {
        if (route.dataset !== d) return;
        everything = all.map((s, i) => ({
          image: s.image,
          name: s.slide || s.case,
          page: Math.floor(i / data.page) + 1,
          text: [s.case, s.slide, s.stain, s.organ, s.stains, s.organs].filter(Boolean).join(" "),
          note: [s.organ, s.stain].filter(Boolean).join(", "),
          scans: said(s.scans?.split(",").filter(Boolean) ?? []),
          has: {
            marks: s.marks ? [s.marks] : [],
            stain: s.stains ? s.stains.split("|") : [],
            organ: s.organs ? s.organs.split("|") : [],
            scans: said(s.scans?.split(",").filter(Boolean) ?? []),
          },
          published: { stain: s.stain, organ: s.organ },
        }));
      })
      .catch((e) => (error = e.message));
  });
  // Back from one of the list's slides: as far down as it was left.
  let back = $state.raw(leftAt?.address === location.hash ? leftAt : null);
  leftAt = null;
  $effect(() => { route.dataset; route.query; most = untrack(() => back?.most) ?? SHOWN; });
  const leave = (e, image) => (leftAt = { address: location.hash, image, top: e.currentTarget.getBoundingClientRect().top, most });

  // ---- slides ticked for one's own project ----
  let ticked = $state([]);
  /// The dialog about where they go, and their patients' scans: { to }.
  let adding = $state(null);
  $effect(() => { route.dataset; ticked = []; });
  const isTicked = (image) => ticked.some((t) => t.image === image);
  const tick = ({ image, name, scans }) => (ticked = isTicked(image) ? ticked.filter((t) => t.image !== image) : [...ticked, { image, name, scans }]);
  // The project they came here from, or put slides in last.
  const into = $derived(hasOwn() ? filling() : null);
  function put() {
    if (!into || ticked.some((t) => t.scans.length)) return (adding = { to: into?.id });
    add(into.id, ticked);
    ticked = [];
  }
  const found = $derived(route.dataset && filtering && everything ? filtered(everything, words, picked) : null);
  const shown = $derived(
    found
      ? found.slice(0, most)
      : (slides ?? []).map((s) => ({ image: s.image, name: s.name, page: route.page, scans: said(s.scans ?? []), note: [s.fields.Organ, s.fields.Stain].filter(Boolean).join(", ") })),
  );

  $effect(() => {
    // The words of the address are taken over just after it is read.
    const asked = new URLSearchParams(route.query).get("q") ?? "";
    if (!back || words.trim() !== asked.trim() || !(filtering ? found : slides)) return;
    const { image, top } = back;
    back = null;
    drawn().then(() => {
      const tile = document.getElementById(`slide-${image}`);
      if (tile) scrollBy({ top: tile.getBoundingClientRect().top - top, behavior: "instant" });
    });
  });

  const options = $derived(
    !route.dataset ? counted(items, words, picked, keys) : everything && filtering ? counted(everything, words, picked, keys) : values,
  );
  const result = $derived(
    !route.dataset ? count(datasets.length, "dataset") : count(found?.length ?? dataset?.slides ?? 0, "slide"),
  );
  // A lone value filters only when some slides are without it.
  const offered = $derived(groups.map((g) => ({ ...g, options: options[g.key] ?? [], alone: g.key !== "stain" && g.key !== "organ" })));
</script>

{#snippet credit(d)}
  <p class="credit muted">{d.licence === "NOASSERTION" ? "No licence stated" : d.licence}{#if d.citation}{" · "}{d.citation}{/if}{#if d.homepage}{" · "}<a href={d.homepage} target="_blank" rel="noopener">Dataset page</a>{/if}</p>
{/snippet}

{#snippet card({ d, has })}
  <li><a class="tile set" href={href.catalog(d.id, 1, d.needs ? "" : carried(d, picked))}>
    <strong>{d.title}</strong>
    <span class="muted">{count(d.slides, "slide")}{#if d.needs === "download" && d.bytes}, {size(d.bytes)}{/if} · {d.licence === "NOASSERTION" ? "no licence stated" : d.licence}</span>
    <span class="muted">{[d.organs.slice(0, 4).join(", ") + (d.organs.length > 4 ? ` and ${d.organs.length - 4} more` : ""), d.stains.slice(0, 3).join(", ")].filter(Boolean).join(" · ")}</span>
    {#if d.needs || has.marks.length || has.scans.length}
      <span class="tags">
        {#if d.needs}<span class="needs">{NEEDS[d.needs]}</span>{/if}
        {#each has.marks as m (m)}<span>{m}</span>{/each}
        {#if has.scans.length}<span>Also has {has.scans.join(", ")}</span>{/if}
      </span>
    {/if}
  </a></li>
{/snippet}

<main class="page">
  {#if !data}
    {#if publicSite() && !catalog.read}
      <p class="muted" role="status">Loading the catalog…</p>
    {:else}
      <h1>Data catalog</h1>
      <p role="status">This {publicSite() ? "site" : "server"} has no data catalog.</p>
      <p class="muted">The catalog of public datasets is on <a href={`https://patina.bio/app/${href.catalog(route.dataset)}`} target="_blank" rel="noopener">patina.bio</a>, and in the desktop app under <strong>File &gt; Data catalog…</strong></p>
    {/if}
  {:else if !route.dataset}
    <h1>Data catalog</h1>
    <p class="muted">{n(data.slides)} slides from {data.datasets.length} public datasets open here, free to show with credit (CC0 and CC BY).{#if data.elsewhere?.length}{" "}{data.elsewhere.length} more datasets need the desktop app, and most of those a download.{/if}</p>
    {#if into}
      <p class="into">Adding slides to <strong>{into.name}</strong>. Open a dataset and tick the slides you want. <button class="ghost" type="button" onclick={() => fill(null)}>Stop</button></p>
    {/if}
    <div class="with-filters">
      <Filters groups={offered} {picked} {result} onpick={pick} onclear={clear} />
      <div class="bar">
        <label class="find"><span class="sr-only">Filter datasets</span><input type="search" placeholder="Filter datasets" bind:value={words} oninput={typed} /></label>
        <label><span class="sr-only">Order</span>
          <select bind:value={sort}><option value="name">By name</option><option value="slides">Most slides first</option></select></label>
        <span class="muted" role="status">{datasets.length} of {items.length} datasets</span>
      </div>
      <div>
        {#each lists as some, i (i)}
          {#if i && some.length}
            <h2 id="elsewhere">For the desktop app</h2>
            <p class="muted">These slides don't open on this site. Each dataset says why, and how to get it.</p>
          {/if}
          {#if some.length}<ul class="sets" aria-labelledby={i ? "elsewhere" : undefined}>{#each some as item (item.d.id)}{@render card(item)}{/each}</ul>{/if}
        {/each}
        {#if !datasets.length}<p class="muted">No dataset fits. Remove a filter or change the words.</p>{/if}
      </div>
    </div>
  {:else if away}
    <h1>{away.title}</h1>
    <p class="muted">{away.description}</p>
    {@render credit(away)}
    <Elsewhere dataset={away} />
  {:else if !dataset}
    <p class="error" role="alert">This site has no dataset called {route.dataset}. <a href={href.catalog()}>All datasets</a></p>
  {:else}
    <h1>{dataset.title}</h1>
    <p class="muted">{dataset.description}</p>
    {@render credit(dataset)}
    {#if withScans}<p>{dataset.scanned === 1 ? "1 patient has" : `${n(dataset.scanned)} patients have`} {all(said(dataset.scans), "disjunction")} that can go in your project with their slides.</p>{/if}
    <div class="with-filters">
      <Filters groups={offered} {picked} {result} onpick={pick} onclear={clear} />
      <div class="bar">
        <label class="find"><span class="sr-only">Find slides</span><input type="search" placeholder="Find a case, slide, organ or stain" bind:value={words} oninput={typed} /></label>
        <span class="muted" role="status">
          {#if found}{n(found.length)} found
          {:else if filtering}Searching…
          {:else}{count(dataset.slides, "slide")}{/if}
        </span>
      </div>
      <div class="results">
        {#if error}
          <p class="error" role="alert">{error}</p>
        {:else}
          {#if hasOwn()}
            <div class="bar mine">
              <span class="grow" role="status">{ticked.length ? `${count(ticked.length, "slide")} ticked` : `Tick slides to add them to ${into ? into.name : "a project of yours"}`}{ticked.length === AT_ONCE ? ", the most at once" : ""}</span>
              {#if ticked.length}
                <button class="ghost" type="button" onclick={() => (ticked = [])}>Untick all</button>
                {#if into}<button type="button" onclick={() => (adding = {})}>Another project</button>{/if}
                <button class="primary" type="button" onclick={put}><span>Add to {into ? into.name : "my project"}</span></button>
              {/if}
            </div>
          {/if}
          {#if found && !found.length}<p class="muted">No slide fits. Remove a filter or change the words.</p>{/if}
          <ul class="grid">
            {#each shown as s (s.image)}
              <li><a class="tile" id="slide-{s.image}" href={href.catalogSlide(dataset.id, s.page, s.image)} onclick={(e) => leave(e, s.image)}>
                <img src={cover(s.image)} alt="" loading="lazy" onerror={(e) => e.currentTarget.classList.add("none")} />
                <span class="name">{s.name}</span>
                {#if s.note}<span class="muted small">{s.note}</span>{/if}
                {#if withScans && s.scans.length}<span class="small scans">Patient has {all(s.scans)}</span>{/if}
              </a>
              {#if hasOwn()}<label class="tick"><input type="checkbox" aria-label="Tick {s.name}" checked={isTicked(s.image)} disabled={ticked.length >= AT_ONCE && !isTicked(s.image)} onchange={() => tick(s)} /></label>{/if}</li>
            {/each}
          </ul>
          {#if found && found.length > most}
            <p class="pages"><button type="button" onclick={() => (most += SHOWN)}>Show more ({n(found.length - most)} left)</button></p>
          {:else if !filtering && dataset.pages > 1}
            <nav class="pages" aria-label="Pages">
              {#if route.page > 1}<a href={href.catalog(dataset.id, route.page - 1)}>Previous</a>{/if}
              <span class="muted">Page {route.page} of {dataset.pages}</span>
              {#if route.page < dataset.pages}<a href={href.catalog(dataset.id, route.page + 1)}>Next</a>{/if}
            </nav>
          {/if}
        {/if}
      </div>
    </div>
  {/if}
</main>
{#if adding}<AddTo slides={ticked} to={adding.to} onclose={() => (adding = null)} onadded={() => (ticked = [])} />{/if}

<style>
  .sets { list-style: none; padding: 0; margin: 0; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(min(18rem, 100%), 1fr)); }
  .set { display: flex; flex-direction: column; gap: 4px; padding: 12px 14px; height: 100%; }
  .tags { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 4px; font-size: 13px; }
  .tags span { background: var(--raised); border-radius: 4px; padding: 1px 7px; }
  .tags .needs { background: none; outline: 1px solid var(--accent); }
  .credit { overflow-wrap: anywhere; }
  .pages { display: flex; gap: 16px; align-items: center; justify-content: center; margin: 20px 0; }
  .pages a, .pages button { padding: 10px 14px; }
  .grid li { position: relative; }
  .tick { position: absolute; left: 0; top: 0; padding: 10px; cursor: pointer; }
  .tick input { display: block; width: 22px; height: 22px; margin: 0; accent-color: var(--accent); }
  .into { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 6px; background: var(--panel); border: 1px solid var(--accent); border-radius: 10px; padding: 10px 14px; }
  .into button { margin-left: auto; }
  /* In reach however far down the slides are. */
  .mine { position: sticky; top: var(--top); z-index: 4; background: var(--bg); padding: 8px 0; margin: 0 0 8px; gap: 8px; }
  .mine .grow { flex: 1 1 auto; overflow: visible; }
  .mine .primary { max-width: 100%; }
  .mine .primary span { display: block; overflow: hidden; text-overflow: ellipsis; }
  /* No picture yet: the card is its text, not an empty box. */
  img:global(.none) { display: none; }
  .grid .small { padding: 0 10px 8px; }
  .scans { color: #6ea8fe; font-weight: 600; }
  @media (min-width: 900px) {
    .with-filters { display: grid; grid-template-columns: 240px minmax(0, 1fr); column-gap: 28px; align-content: start; }
    .with-filters > :global(*) { grid-column: 2; }
    .with-filters > :global(.filters) { grid-column: 1; grid-row: 1 / span 20; }
    /* Beside the results however long either is: a pick far down the filters
       must not leave its few results out of sight above. */
    .with-filters > :global(.filters) { position: sticky; top: calc(var(--top) + 8px); align-self: start; max-height: calc(100dvh - var(--top) - 16px); overflow-y: auto; overscroll-behavior: contain; }
  }
  @media (max-width: 899px) {
    .bar { gap: 10px; }
    .find { flex: 1 1 100%; }
    .find input { width: 100%; min-height: 44px; font-size: 16px; }
    select { min-height: 40px; }
    .mine button { min-height: 44px; }
    .grid { grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); }
  }
</style>
