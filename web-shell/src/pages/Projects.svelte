<script>
  // Every project, with a filter: what Projects in the rail shows when none
  // is open.
  import { ALL, href, go } from "../lib/router.svelte.js";
  import { hasOwn, publicSite } from "../lib/session.svelte.js";
  import { mayMake } from "../lib/organise.svelte.js";
  import NewProject from "../parts/NewProject.svelte";
  import ProjectCards from "../parts/ProjectCards.svelte";
  let { projects } = $props();
  let filter = $state("");
  const has = (p) => `${p.name} ${p.description ?? ""}`.toLowerCase().includes(filter.trim().toLowerCase());
  const own = $derived(hasOwn() ? projects.filter((p) => p.mine) : []);
  const rest = $derived(projects.filter((p) => !own.includes(p)));
</script>

<main class="page">
  <div class="head"><h1>Projects</h1>
    {#if !publicSite() && projects.length}<a class="button" href={href.tab(ALL, "summary")}>Patients in all projects</a>{/if}</div>
  {#if projects.length > 8}
    <div class="bar">
      <label>
        <span class="sr-only">Filter projects</span>
        <input type="search" placeholder="Filter projects" bind:value={filter} />
      </label>
    </div>
  {/if}
  {#if hasOwn()}
    <section aria-labelledby="own-h">
      <h2 id="own-h">My projects</h2>
      <NewProject onmade={(id) => go(href.project(id))} />
      {#if own.length}<ProjectCards projects={own.filter(has)} compact />{/if}
    </section>
  {/if}
  {#if !publicSite()}<NewProject onmade={(id) => go(href.project(id))} />{/if}
  <section class="all" aria-labelledby="all-h">
    {#if publicSite()}<h2 id="all-h">Examples</h2>{:else}<h2 id="all-h" class="sr-only">All projects</h2>{/if}
    {#if rest.length}<ProjectCards projects={rest.filter(has)} />
    {:else}<p class="muted">No projects yet. {#if mayMake()}Make one here, or in the Mac app from slides on your computer.{/if} Projects shared with you show here.</p>{/if}
  </section>
</main>

<style>
  .all { margin-top: 20px; }
  .head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 16px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .head .button { min-height: 44px; } }
</style>
