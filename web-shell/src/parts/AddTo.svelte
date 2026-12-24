<script>
  // Put slides of the data catalog in one of the person's own projects, or
  // in a new one. A dialog over the page.
  import { href } from "../lib/router.svelte.js";
  import { ownProjects, addSlides } from "../lib/projects.svelte.js";
  import NewProject from "./NewProject.svelte";
  /// `images`: image ids, all of one dataset.
  let { images, onclose, onadded = () => {} } = $props();
  let dialog;
  let busy = $state(null);
  let error = $state(null);
  let done = $state(null);
  $effect(() => dialog.showModal());

  const what = (n) => `${n} slide${n === 1 ? "" : "s"}`;
  async function add(id) {
    busy = id;
    error = null;
    try {
      const r = await addSlides(id, images);
      const failed = r.slides.filter((s) => s.error);
      if (failed.length) error = `${what(failed.length)} could not be added: ${failed[0].error}`;
      const first = r.slides.find((s) => s.id);
      if (first) {
        done = { id, name: ownProjects().find((p) => p.id === id)?.name, added: r.added, existing: r.existing, slide: images.length === 1 ? first.id : null };
        onadded();
      }
    } catch (e) {
      error = e.message;
    } finally {
      busy = null;
    }
  }
</script>

<dialog bind:this={dialog} aria-labelledby="addto-h" {onclose}>
  <h2 id="addto-h">Add {what(images.length)} to my project</h2>
  {#if done}
    <p role="status">{done.added ? `Added ${what(done.added)} to` : "Already in"} {done.name}{done.added && done.existing ? `. ${what(done.existing)} already there` : ""}.</p>
    <p><a class="button primary" href={done.slide ? href.slide(done.id, done.slide) : href.project(done.id)} onclick={() => dialog.close()}>{done.slide ? "Open it there" : "Open the project"}</a></p>
  {:else}
    {#if ownProjects().length}
      <ul class="stack">
        {#each ownProjects() as p (p.id)}
          <li><button class="wide" disabled={!!busy} onclick={() => add(p.id)}>{busy === p.id ? `Adding to ${p.name}…` : p.name}</button></li>
        {/each}
      </ul>
    {/if}
    <NewProject onmade={add} />
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <p class="end"><button onclick={() => dialog.close()}>{done ? "Stay here" : "Cancel"}</button></p>
</dialog>

<style>
  dialog { width: min(420px, calc(100vw - 32px)); background: var(--panel); color: var(--text); border: 1px solid var(--line); border-radius: 12px; padding: 18px; }
  dialog::backdrop { background: #0009; }
  h2 { margin: 0 0 14px; font-size: 17px; text-transform: none; letter-spacing: 0; color: var(--text); }
  .stack button { text-align: left; overflow-wrap: anywhere; }
  .end { margin: 16px 0 0; text-align: right; }
</style>
