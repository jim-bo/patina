<script>
  // The patients of every project the person may see: the same summary, list
  // and filter as in one project (Project.svelte), with the study to compare
  // by. A patient opens in a project they are in.
  import { untrack } from "svelte";
  import { ALL, href, route } from "../lib/router.svelte.js";
  import { publicSite } from "../lib/session.svelte.js";
  import { pts, searchAll, loadSummary, loadList, question, order, many } from "../lib/patients.svelte.js";
  import Measured from "../parts/Measured.svelte";
  import PatientFilter from "../parts/PatientFilter.svelte";
  import PatientSummary from "../parts/PatientSummary.svelte";
  import PatientTable from "../parts/PatientTable.svelte";
  const TABS = [["summary", "Summary"], ["patients", "Patients"]];
  $effect(() => untrack(searchAll));
  const here = $derived(pts.project === ALL);
  /// Once typing or clicking has stopped for a moment.
  const soon = (work) => {
    const t = setTimeout(() => untrack(() => void work()), 120);
    return () => clearTimeout(t);
  };
  $effect(() => {
    void question();
    if (here && !publicSite()) return soon(loadSummary);
  });
  $effect(() => {
    void order();
    if (here && !publicSite() && route.tab === "patients") return soon(loadList);
  });
  const covered = $derived(here ? pts.sum?.projects : null);
</script>

<main class="page">
  <h1>Patients in all projects</h1>
  {#if publicSite()}<p class="muted">This site has no patient data.</p>
  {:else}
    {#if pts.error}<p class="error" role="alert">{pts.error}</p>{/if}
    {#if !covered}{#if !pts.error}<p class="muted" role="status">Reading the projects…</p>{/if}
    {:else}
      {#if covered.failed.length}<p class="error" role="alert">{many(covered.failed.length, "project")} could not be read, so {covered.failed.length === 1 ? "its" : "their"} patients are missing here.</p>{/if}
      {#if !covered.read.length}
        <p class="muted">No project you can see has patient data yet. Add it on the Summary tab of a project.</p>
      {:else}
        <p class="muted">{many(covered.read.length, "project")} with patient data{covered.without ? `, and ${covered.without.toLocaleString("en")} without` : ""}. A patient of a public study who is in several projects is counted once. Patients of no public study are counted in each project, because two projects can use the same name for two people.</p>
        <nav class="tabs" aria-label="Parts of the page">
          {#each TABS as [t, name] (t)}<a href={href.tab(ALL, t)} aria-current={route.tab === t ? "page" : undefined}>{name}</a>{/each}
        </nav>
        <PatientFilter />
        <Measured />
        {#if route.tab === "patients"}<PatientTable project={ALL} />{:else}<PatientSummary project={ALL} />{/if}
      {/if}
    {/if}
  {/if}
</main>
