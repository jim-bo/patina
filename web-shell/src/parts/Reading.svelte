<script>
  // On a slide of a project read independently: that others' work is hidden,
  // saying you have finished, and who else has.
  import { route } from "../lib/router.svelte.js";
  import { finish, iFinished, loadReading, othersDone, reads } from "../lib/reading.svelte.js";
  import Dialog from "./Dialog.svelte";
  $effect(() => {
    void route.slide;
    loadReading(route.project);
  });
  const done = $derived(iFinished(route.slide));
  const others = $derived(othersDone(route.slide));
  let sure = $state(false);
  let error = $state(null);
  async function yes() {
    error = null;
    try {
      await finish(route.project, route.slide);
      return true;
    } catch (e) {
      error = e.message;
    }
  }
</script>

{#if route.slide && reads(route.project)}
  <section class="reading" aria-label="Independent reading">
    {#if done}
      <p><b>You have finished this slide.</b> {others ? `${others} too, so you see each other's outlines and notes.` : "When someone else has too, you will see each other's outlines and notes."}</p>
    {:else}
      <p><b>You are reading independently.</b> What others outline and write on this slide is hidden until you finish.{others ? ` ${others} finished.` : ""}</p>
      <button class="add" onclick={() => (sure = true)}>I've finished this slide</button>
    {/if}
  </section>
{/if}
{#if sure}
  <Dialog title="Finished with this slide?" action="I've finished" cancel="Keep reading" onsubmit={yes} onclose={() => (sure = false)}>
    <p>You will see the outlines and notes of everyone else who has finished, and they will see yours. This can't be taken back.</p>
    <p>You can still change your own outlines afterwards.</p>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Dialog>
{/if}

<style>
  .reading { margin-bottom: 14px; }
  .reading p { margin: 0 0 8px; }
</style>
