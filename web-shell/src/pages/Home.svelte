<script>
  // Home: carry on where you left off, your projects, recent slides. Plain
  // HTML from GET /api/v1/home, so it shows before any wasm loads.
  import { onMount } from "svelte";
  import { api, thumbnail } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";

  let { projects } = $props();
  let home = $state(null);
  onMount(async () => {
    home = await api("/home").catch(() => null);
  });

  const when = (at) => {
    const d = new Date(at);
    return Number.isNaN(+d) ? at : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  };
  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
</script>

<main class="page">
  <h1>Home</h1>

  {#if home?.continue}
    {@const c = home.continue}
    <section aria-labelledby="continue-h">
      <h2 id="continue-h">Continue</h2>
      <a class="continue" href={href.slide(c.project, c.slide)}>
        <img src={thumbnail(c.project, c.slide)} alt="" loading="lazy" />
        <span>
          <strong>{c.slide_name}</strong>
          <span class="muted">{c.project_name} · opened {when(c.at)}</span>
        </span>
      </a>
    </section>
  {/if}

  <section aria-labelledby="projects-h">
    <h2 id="projects-h">Projects</h2>
    {#if projects.length === 0}
      <p class="muted">No projects yet.</p>
    {:else}
      <ul class="cards">
        {#each home?.projects ?? projects as p (p.id)}
          <li>
            <a class="card" href={href.project(p.id)}>
              <strong>{p.name}</strong>
              {#if p.description}<span class="muted clamp">{p.description}</span>{/if}
              {#if p.slides !== undefined}<span class="muted">{count(p.slides, "slide", "slides")}</span>{/if}
            </a>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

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
</main>
