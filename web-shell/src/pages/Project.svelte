<script>
  // A project's slides as a grid of thumbnails, with a filter. Plain HTML
  // from the REST API; opening a slide starts the viewer.
  import { api, thumbnail } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";

  let { id, project } = $props();
  let slides = $state(null);
  let filter = $state("");
  let error = $state(null);

  $effect(() => {
    const p = id;
    slides = null;
    error = null;
    api(`/projects/${encodeURIComponent(p)}/slides`)
      .then((s) => (slides = s))
      .catch((e) => (error = String(e.message || e)));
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
