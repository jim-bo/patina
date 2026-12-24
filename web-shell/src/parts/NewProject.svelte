<script>
  // Make a project: a name and a button.
  import { createProject } from "../lib/projects.svelte.js";
  let { onmade } = $props();
  let name = $state("");
  let busy = $state(false);
  let error = $state(null);
  async function make(e) {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      const id = await createProject(name.trim());
      name = "";
      onmade(id);
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

<form onsubmit={make}>
  <input aria-label="Name of the new project" placeholder="Name of the new project" required maxlength="100" bind:value={name} />
  <button class="primary" type="submit" disabled={busy}>{busy ? "Making…" : "New project"}</button>
</form>
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  form { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
  input { flex: 0 1 240px; min-width: 0; }
  @media (max-width: 720px) { input, button { min-height: 44px; font-size: 16px; } input { flex: 1; } }
</style>
