<script>
  // Put slides of the data catalog in one of the person's own projects, or
  // in a new one. A dialog over the page, which closes once it is known
  // where they go: parts/Adding.svelte tells the rest.
  import { ownProjects } from "../lib/projects.svelte.js";
  import { add, fill } from "../lib/adding.svelte.js";
  import NewProject from "./NewProject.svelte";
  /// `slides`: { image, name }, all of one dataset.
  let { slides, onclose, onadded = () => {} } = $props();
  let dialog;
  $effect(() => dialog.showModal());

  const what = (n) => `${n} slide${n === 1 ? "" : "s"}`;
  function put(id) {
    add(id, slides);
    fill(id);
    onadded();
    dialog.close();
  }
</script>

<dialog bind:this={dialog} aria-labelledby="addto-h" {onclose}>
  <h2 id="addto-h">Add {what(slides.length)} to my project</h2>
  {#if ownProjects().length}
    <p class="muted">Which one?</p>
    <ul class="stack">
      {#each ownProjects() as p (p.id)}
        <li><button class="wide" onclick={() => put(p.id)}>{p.name}</button></li>
      {/each}
    </ul>
    <p class="muted">Or a new one:</p>
  {/if}
  <NewProject onmade={put} />
  <p class="end"><button onclick={() => dialog.close()}>Cancel</button></p>
</dialog>

<style>
  dialog { width: min(420px, calc(100vw - 32px)); max-height: calc(100dvh - 32px); overflow: auto; background: var(--panel); color: var(--text); border: 1px solid var(--line); border-radius: 12px; padding: 18px; }
  dialog::backdrop { background: #0009; }
  h2 { margin: 0 0 14px; font-size: 17px; text-transform: none; letter-spacing: 0; color: var(--text); }
  p { margin: 0 0 8px; }
  .stack button { text-align: left; overflow-wrap: anywhere; white-space: normal; min-height: 44px; }
  .end { margin: 16px 0 0; text-align: right; }
</style>
