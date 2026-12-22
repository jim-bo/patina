<script>
  // A project's slides as a grid of thumbnails, with a filter. Plain HTML
  // from the REST API; opening a slide starts the viewer.
  import { api, thumbnail } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";

  let { id, project } = $props();
  let slides = $state(null);
  let filter = $state("");
  let error = $state(null);
  // Radiology studies in the project's DICOM archive (QIDO-RS), if any.
  let studies = $state([]);
  const tag = (d, t) => d[t]?.Value?.[0];

  $effect(() => {
    const p = id;
    slides = null;
    error = null;
    api(`/projects/${encodeURIComponent(p)}/slides`)
      .then((s) => (slides = s))
      .catch((e) => (error = String(e.message || e)));
    studies = [];
    api(`/projects/${encodeURIComponent(p)}/dicomweb/studies?includefield=00081030`)
      .then((list) => (studies = (list ?? []).map((d) => ({
        uid: tag(d, "0020000D"),
        description: tag(d, "00081030") || "Study",
        date: tag(d, "00080020") ?? "",
        modalities: d["00080061"]?.Value ?? [],
        series: tag(d, "00201206"),
        images: tag(d, "00201208"),
      })).filter((x) => x.uid)))
      .catch(() => {});
  });

  const shown = $derived(
    (slides ?? []).filter((s) => !filter || s.name.toLowerCase().includes(filter.toLowerCase())),
  );
</script>

<main class="page">
  <h1>{project?.name ?? "Project"}</h1>
  {#if project?.description}<p class="muted">{project.description}</p>{/if}

  <div class="bar">
    <label>
      <span class="sr-only">Filter slides</span>
      <input type="search" placeholder="Filter slides" bind:value={filter} />
    </label>
    {#if slides}<span class="muted">{shown.length} of {slides.length} slides</span>{/if}
  </div>

  {#if studies.length}
    <h2>Radiology studies</h2>
    <ul class="studies">
      {#each studies as st (st.uid)}
        <li>
          <a class="tile study" href={href.study(id, st.uid)}>
            <span class="name">{st.description}</span>
            <span class="muted">{st.modalities.join(", ")}{st.series ? ` · ${st.series} series` : ""}{st.images ? ` · ${st.images} images` : ""}{st.date ? ` · ${st.date.slice(0, 4)}` : ""}</span>
          </a>
        </li>
      {/each}
    </ul>
    <h2>Slides</h2>
  {/if}

  {#if error}
    <p class="error" role="alert">{error}</p>
  {:else if !slides}
    <p class="muted" role="status">Loading slides…</p>
  {:else}
    <ul class="grid">
      {#each shown as s (s.id)}
        <li>
          <a class="tile" href={href.slide(id, s.id)}>
            <img src={thumbnail(id, s.id)} alt="" loading="lazy" />
            <span class="name">{s.name}</span>
          </a>
        </li>
      {/each}
    </ul>
  {/if}
</main>

<style>
  .studies { list-style: none; padding: 0; display: grid; gap: 8px; grid-template-columns: repeat(auto-fill, minmax(16rem, 1fr)); }
  .study { display: flex; flex-direction: column; gap: 4px; padding: 12px 14px; }
</style>
