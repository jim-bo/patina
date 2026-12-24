<script>
  // Put slides of the data catalog in one of the person's own projects, or
  // in a new one. A dialog over the page, which closes once it is known
  // where they go: parts/Adding.svelte tells the rest.
  import { ownProjects } from "../lib/projects.svelte.js";
  import { add, fill } from "../lib/adding.svelte.js";
  import Dialog from "./Dialog.svelte";
  import NewProject from "./NewProject.svelte";
  /// `slides`: { image, name }, all of one dataset.
  let { slides, onclose, onadded = () => {} } = $props();
  let dialog;

  const what = (n) => `${n} slide${n === 1 ? "" : "s"}`;
  function put(id) {
    add(id, slides);
    fill(id);
    onadded();
    dialog.close();
  }
</script>

<Dialog bind:this={dialog} title="Add {what(slides.length)} to my project" {onclose}>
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
</Dialog>
