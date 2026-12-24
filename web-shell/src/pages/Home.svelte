<script>
  // Home: carry on where you left off, your projects as cards with a cover
  // from one of their slides, recent slides. Plain HTML from GET
  // /api/v1/home, so it shows before any wasm loads.
  import { api, thumbnail } from "../lib/api.js";
  import { href, go } from "../lib/router.svelte.js";
  import { session, displayName, isGuest, publicSite, hasOwn, signInUrl } from "../lib/session.svelte.js";

  import { catalog, loadCatalog } from "../lib/catalog.svelte.js";
  import NewProject from "../parts/NewProject.svelte";

  let { projects } = $props();
  $effect(() => { loadCatalog(); });
  let home = $state(null);
  let covers = $state({});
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

  // A cover per project: its first slide's thumbnail, one project at a
  // time so the page itself never waits.
  $effect(() => {
    const ids = [...own, ...list].map((p) => p.id).filter((id) => !(id in covers));
    if (!ids.length) return;
    let stop = false;
    (async () => {
      for (const id of ids) {
        if (stop) return;
        const slides = await api(`/projects/${encodeURIComponent(id)}/slides`).catch(() => []);
        covers[id] = slides[0] ? thumbnail(id, slides[0].id) : null;
      }
    })();
    return () => (stop = true);
  });

  const when = (at) => {
    const d = new Date(at);
    return Number.isNaN(+d) ? at : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  };
  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const me = $derived(session.me?.user?.login);
  function access(p) {
    if (p.owner && p.owner === me) return "Yours";
    return (
      { "read-write": "You can edit", "read-annotate": "You can annotate", "read-only": "View only", private: "Private" }[p.level] ?? ""
    );
  }
  const detail = (p) => [p.group && `Group ${p.group}`, p.owner && `owner ${p.owner}`].filter(Boolean).join(", ");
</script>

{#snippet cards(ps, compact)}
  <ul class={["cards", { compact }]}>
    {#each ps as p (p.id)}
      <li>
        <a class="card" href={href.project(p.id)} title={detail(p) || undefined}>
          {#if covers[p.id]}
            <img class="cover" src={covers[p.id]} alt="" loading="lazy" onerror={() => (covers[p.id] = null)} />
          {:else}
            <span class="cover blank" aria-hidden="true"></span>
          {/if}
          <span class="body">
            <strong class="clamp">{p.name}</strong>
            <span class="muted small">
              {[p.slides !== undefined && count(p.slides, "slide", "slides"), access(p)].filter(Boolean).join(" · ")}
            </span>
            {#if p.description}<span class="muted clamp small">{p.description}</span>{/if}
          </span>
        </a>
      </li>
    {/each}
  </ul>
{/snippet}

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
      {#if own.length}{@render cards(own, true)}{/if}
    </section>
  {/if}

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
      <p class="muted">No projects yet. Projects shared with you, and ones you make in the desktop app, show here.</p>
    {:else}
      {@render cards(shown)}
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

<style>
  .compact { margin-top: 14px; }
  /* A phone shows several of one's own projects at once. */
  @media (max-width: 720px) {
    .compact { grid-template-columns: 1fr; gap: 8px; }
    .compact .card { flex-direction: row; align-items: center; gap: 0; }
    .compact .cover { width: 112px; flex: none; aspect-ratio: 4 / 3; }
  }
</style>
