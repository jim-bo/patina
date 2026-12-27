<script>
  // Home: carry on where you left off, your projects as cards with a cover
  // from one of their slides, recent slides. Plain HTML from GET
  // /api/v1/home, so it shows before any wasm loads.
  import { api, thumbnail } from "../lib/api.js";
  import { href, go } from "../lib/router.svelte.js";
  import { session, displayName, isGuest, publicSite, hasOwn, signInUrl } from "../lib/session.svelte.js";

  import { catalog, loadCatalog } from "../lib/catalog.svelte.js";
  import ProjectCards from "../parts/ProjectCards.svelte";
  import Learn from "../parts/Learn.svelte";
  import { mayMake } from "../lib/organise.svelte.js";
  import NewProject from "../parts/NewProject.svelte";

  let { projects } = $props();
  $effect(() => { loadCatalog(); });
  let home = $state(null);
  let filter = $state("");

  $effect(() => {
    // A visitor has no recent slides.
    if (publicSite() && !session.me) return;
    api("/home")
      .then((h) => (home = h))
      .catch(() => (home = null));
  });

  // On a public site a person's own projects come first, then the site's.
  const own = $derived.by(() => {
    if (!hasOwn()) return [];
    const known = new Map((home?.projects ?? []).map((p) => [p.id, p]));
    return projects.filter((p) => p.mine).map((p) => ({ ...p, ...known.get(p.id) }));
  });
  const list = $derived(publicSite() ? projects.filter((p) => !p.mine) : (home?.projects ?? projects));
  const shown = $derived(
    list.filter((p) => !filter || `${p.name} ${p.description ?? ""}`.toLowerCase().includes(filter.toLowerCase())),
  );

  const when = (at) => {
    const d = new Date(at);
    return Number.isNaN(+d) ? at : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  };
</script>

<main class="page">
  <div class="hello">
    <h1>Home</h1>
    <p class="muted">
      {[session.server?.name ?? home?.server, displayName() && `signed in as ${displayName()}`, isGuest() && "guest account", publicSite() && !session.me && "view only: look at anything, change nothing"]
        .filter(Boolean)
        .join(" · ")}
    </p>
  </div>

  {#if home?.continue}
    <section aria-labelledby="continue-h">
      <h2 id="continue-h">Continue</h2>
      <a class="continue" href={href.slide(home.continue.project, home.continue.slide)}>
        <img src={thumbnail(home.continue.project, home.continue.slide)} alt="" loading="lazy" />
        <span>
          <strong>{home.continue.slide_name}</strong>
          <span class="muted">{home.continue.project_name} · opened {when(home.continue.at)}</span>
          <span class="button primary">Continue</span>
        </span>
      </a>
    </section>
  {/if}

  {#if hasOwn()}
    <section aria-labelledby="own-h">
      <h2 id="own-h">My projects</h2>
      {#if !own.length}
        <p class="muted">Make a project, then add slides to it from the data catalog. You can draw on them, write notes and export your annotations. Only you can see it.</p>
      {/if}
      <NewProject onmade={(id) => go(href.project(id))} />
      {#if own.length}<ProjectCards projects={own} compact />{/if}
    </section>
  {/if}

  {#if publicSite()}<Learn />{/if}

  <section aria-labelledby="projects-h">
    <div class="section-head">
      <h2 id="projects-h">{publicSite() ? "Examples" : "Projects"}</h2>
      {#if list.length > 8}
        <label>
          <span class="sr-only">Filter projects</span>
          <input type="search" placeholder="Filter projects" bind:value={filter} />
        </label>
      {/if}
    </div>
    {#if list.length === 0}
      <p class="muted">No projects yet. {#if mayMake()}<a href={href.projects()}>Make one</a>, or wait for one to be shared with you.{:else}A project that someone shares with you shows here.{/if}</p>
    {:else}
      <ProjectCards projects={shown} />
    {/if}
  </section>

  {#if signInUrl()}
    <section aria-labelledby="own-h">
      <h2 id="own-h">My projects</h2>
      <p class="muted">Sign in to make your own projects from the slides here, draw on them and export your annotations. Sign-in is open to people from invited institutions.</p>
      <a class="button primary" href={signInUrl()}>Sign in</a>
    </section>
  {/if}

  {#if catalog.data}
    <section aria-labelledby="catalog-h">
      <h2 id="catalog-h">Data catalog</h2>
      <p>{catalog.data.slides.toLocaleString()} more slides from {catalog.data.datasets.length} public datasets. <a href={href.catalog()}>Browse the catalog</a></p>
    </section>
  {/if}

  {#if home?.recent?.length}
    <section aria-labelledby="recent-h">
      <h2 id="recent-h">Recent slides</h2>
      <ul class="rows">
        {#each home.recent as r (r.project + r.slide)}
          <li>
            <a href={href.slide(r.project, r.slide)}>{r.slide_name}</a>
            <span class="muted">{r.project_name} · {when(r.at)}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if home?.help?.docs}
    <section aria-labelledby="help-h">
      <h2 id="help-h">Help</h2>
      <p><a href={home.help.docs}>Documentation</a></p>
    </section>
  {/if}
</main>
