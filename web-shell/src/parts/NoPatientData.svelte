<script>
  // What to do on the Summary and Patients tabs of a project without tables.
  import { onMount } from "svelte";
  import { pts, many, loadNamesakes } from "../lib/patients.svelte.js";
  import Namesakes from "./Namesakes.svelte";
  let { may, onadd, onimages = null } = $props();
  const known = $derived(pts.missing.filter((m) => m.published?.length));
  const patients = $derived(pts.missing.reduce((n, m) => n + m.patients, 0));
  let shared = $state([]);
  onMount(() => loadNamesakes(pts.project).then((all) => (shared = all), () => {}));
</script>

<div class="empty">
  <h2>No patient data yet</h2>
  {#if !patients}
    <p>No slide or scan here says which patient it is of, so there is no one to add data about.{#if may}{" "}On the Images tab, tick slides and choose <strong>Set case</strong> to group them by patient.{/if}</p>
    {#if may && onimages}
      <p class="add"><button class="primary" onclick={onimages}>Go to Images</button></p>
    {:else if !may}
      <p class="muted">Someone who may organise this project can set each slide's case on the Images tab.</p>
    {/if}
  {:else}
    <p>This project knows which images belong to which of its {many(patients, "patient")}, but nothing else about them. With a table of them you can filter by stage, compare survival, and go from any number to the images behind it.</p>
    <Namesakes all={shared} />
    {#if may}
      <p class="add">
        {#if known.length}<button class="primary" onclick={() => onadd("published")}>Add published data…</button>{/if}
        <button onclick={() => onadd("file")}>Import a file…</button>
        <button onclick={() => onadd("cells")}>Count cells on slides…</button>
      </p>
      {#if known.length}<p class="muted small">Patina knows a table that was published for {known.map((m) => m.title ?? m.study).join(", ")}. It is read from its publisher, and you see what it holds first.</p>{/if}
    {:else}<p class="muted">Someone who may organise this project can add one.</p>{/if}
  {/if}
</div>

<style>
  .empty { max-width: 620px; padding: 24px; background: var(--panel); border: 1px solid var(--line); border-radius: 12px; }
  h2 { margin: 0 0 8px; font-size: 18px; text-transform: none; letter-spacing: 0; color: var(--text); }
  .add { display: flex; flex-wrap: wrap; gap: 8px; } .add button { min-height: 44px; } p:last-child { margin-bottom: 0; }
</style>
