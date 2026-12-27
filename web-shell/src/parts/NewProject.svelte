<script>
  // Make a project: a name, the group it is for where there are several, and
  // a button.
  import { createProject } from "../lib/projects.svelte.js";
  import { groups, mayMake } from "../lib/organise.svelte.js";
  import { refreshMe } from "../lib/session.svelte.js";
  let { onmade } = $props();
  let name = $state("");
  let group = $state(groups()[0]);
  let busy = $state(false);
  let error = $state(null);
  let slow = $state(false);
  // Someone may have been added to a group since the page opened.
  if (!mayMake()) refreshMe();
  async function make(e) {
    e.preventDefault();
    busy = true;
    error = null;
    const t = setTimeout(() => (slow = true), 2500);
    try {
      const id = await createProject(name.trim(), group);
      name = "";
      onmade(id);
    } catch (e) {
      error = e.message;
    } finally {
      clearTimeout(t);
      busy = slow = false;
    }
  }
</script>

{#if mayMake()}
<form onsubmit={make}>
  <input aria-label="Name of the new project" placeholder="Name of the new project" required maxlength="100" bind:value={name} disabled={busy} />
  {#if groups().length > 1}
    <label>In group <select bind:value={group} disabled={busy}>{#each groups() as g (g)}<option>{g}</option>{/each}</select></label>
  {/if}
  <button class="primary" type="submit" disabled={busy}>{busy ? "Making…" : "New project"}</button>
</form>
{:else}<p class="muted">To make projects you need to be in a group. An owner of a group, or an administrator of this server, can add you to one.</p>{/if}
{#if slow}<p class="muted" role="status">Still making it. The server sleeps when nobody uses it, so the first step can take some seconds.</p>{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  form { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
  input { flex: 0 1 240px; min-width: 0; }
  label { flex-direction: row; align-items: center; gap: 6px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { input, button, select { min-height: 44px; font-size: 16px; } input { flex: 1; } }
</style>
