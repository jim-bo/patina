<script>
  // The data catalog on a view-only site: its datasets, and a dataset's
  // slides page by page. Plain HTML from static lists; opening a slide
  // starts the viewer.
  import { route, href } from "../lib/router.svelte.js";
  import { catalog, loadCatalog, list, allSlides, cover } from "../lib/catalog.svelte.js";

  const SHOWN = 60;
  let filter = $state("");
  let organ = $state("");
  let slides = $state(null);
  let everything = $state(null);
  let error = $state(null);
  let words = $state("");

  $effect(() => { loadCatalog(); });
  const data = $derived(catalog.data);
  const dataset = $derived(data?.datasets.find((d) => d.id === route.dataset));

  const organs = $derived([...new Set((data?.datasets ?? []).flatMap((d) => d.organs))].sort());
  const matches = (text, q) => q.toLowerCase().split(/\s+/).filter(Boolean).every((w) => text.toLowerCase().includes(w));
  const datasets = $derived(
    (data?.datasets ?? []).filter(
      (d) => (!organ || d.organs.includes(organ)) && matches([d.id, d.title, d.description, ...d.organs, ...d.stains].join(" "), filter),
    ),
  );

  // One page of a dataset.
  $effect(() => {
    const [d, page] = [route.dataset, route.page];
    slides = null;
    error = null;
    if (!d) return;
    list(`${d}/${page - 1}.json`)
      .then((s) => { if (route.dataset === d && route.page === page) slides = s; })
      .catch(() => (error = "This page of the catalog could not be read."));
  });
  // A new dataset starts with no filter; the whole list is read only when
  // someone types.
  $effect(() => {
    route.dataset;
    words = "";
    everything = null;
  });
  async function search() {
    const d = route.dataset;
    if (!words.trim() || everything) return;
    const all = await allSlides(d).catch((e) => (error = e.message, []));
    if (route.dataset === d) everything = all;
  }
  const found = $derived(
    words.trim() && everything
      ? everything
          .map((s, i) => ({ image: s.image, name: s.slide || s.case, page: Math.floor(i / data.page) + 1, text: `${s.case} ${s.slide} ${s.stain} ${s.organ}`, note: [s.organ, s.stain].filter(Boolean).join(", ") }))
          .filter((s) => matches(s.text, words))
      : null,
  );
  const shown = $derived(
    found
      ? found.slice(0, SHOWN)
      : (slides ?? []).map((s) => ({ image: s.image, name: s.name, page: route.page, note: [s.fields.Organ, s.fields.Stain].filter(Boolean).join(", ") })),
  );
  const n = (x) => x.toLocaleString();
</script>

<main class="page">
  {#if !data}
    <p class="muted" role="status">{catalog.asked ? "This site shows no catalog." : "Loading the catalog…"}</p>
  {:else if !route.dataset}
    <h1>Data catalog</h1>
    <p class="muted">{n(data.slides)} slides from {data.datasets.length} public datasets, under licences that let anyone show them with credit (CC0 and CC BY). They stream from where their owners publish them. The first close-up of a slide nobody has opened yet can take several seconds.</p>
    <div class="bar">
      <label><span class="sr-only">Filter datasets</span><input type="search" placeholder="Filter datasets" bind:value={filter} /></label>
      <label><span class="sr-only">Organ</span>
        <select bind:value={organ}><option value="">Any organ</option>{#each organs as o (o)}<option>{o}</option>{/each}</select></label>
      <span class="muted">{datasets.length} of {data.datasets.length} datasets</span>
    </div>
    <ul class="sets">
      {#each datasets as d (d.id)}
        <li><a class="tile set" href={href.catalog(d.id)}>
          <strong>{d.title}</strong>
          <span class="muted">{n(d.slides)} {d.slides === 1 ? "slide" : "slides"} · {d.licence}</span>
          <span class="muted">{[d.organs.slice(0, 4).join(", "), d.stains.slice(0, 3).join(", ")].filter(Boolean).join(" · ")}</span>
        </a></li>
      {/each}
    </ul>
  {:else if !dataset}
    <p class="error" role="alert">This site has no dataset called {route.dataset}. <a href={href.catalog()}>All datasets</a></p>
  {:else}
    <h1>{dataset.title}</h1>
    <p class="muted">{dataset.description}</p>
    <p class="credit muted">{dataset.licence} · {dataset.citation}{#if dataset.homepage}{" · "}<a href={dataset.homepage} target="_blank" rel="noopener">Dataset page</a>{/if}</p>
    <div class="bar">
      <label><span class="sr-only">Find slides</span><input type="search" placeholder="Find a case, slide, organ or stain" bind:value={words} oninput={search} /></label>
      <span class="muted" role="status">
        {#if found}{n(found.length)} found{found.length > SHOWN ? `, the first ${SHOWN} shown` : ""}
        {:else if words.trim()}Searching…
        {:else}{n(dataset.slides)} slides{/if}
      </span>
    </div>
    {#if error}
      <p class="error" role="alert">{error}</p>
    {:else}
      <ul class="grid">
        {#each shown as s (s.image)}
          <li><a class="tile" href={href.catalogSlide(dataset.id, s.page, s.image)}>
            <img src={cover(s.image)} alt="" loading="lazy" onerror={(e) => e.currentTarget.classList.add("none")} />
            <span class="name">{s.name}</span>
            {#if s.note}<span class="muted small">{s.note}</span>{/if}
          </a></li>
        {/each}
      </ul>
      {#if !found && dataset.pages > 1}
        <nav class="pages" aria-label="Pages">
          {#if route.page > 1}<a href={href.catalog(dataset.id, route.page - 1)}>Previous</a>{/if}
          <span class="muted">Page {route.page} of {dataset.pages}</span>
          {#if route.page < dataset.pages}<a href={href.catalog(dataset.id, route.page + 1)}>Next</a>{/if}
        </nav>
      {/if}
    {/if}
  {/if}
</main>

<style>
  .sets { list-style: none; padding: 0; display: grid; gap: 10px; grid-template-columns: repeat(auto-fill, minmax(min(18rem, 100%), 1fr)); }
  .set { display: flex; flex-direction: column; gap: 4px; padding: 12px 14px; height: 100%; box-sizing: border-box; }
  .credit { overflow-wrap: anywhere; }
  .pages { display: flex; gap: 16px; align-items: center; justify-content: center; margin: 20px 0; }
  .pages a { padding: 10px 14px; }
  img:global(.none) { visibility: hidden; }
  .grid .small { padding: 0 10px 8px; }
</style>
