<script>
  // #/tours/ID: a link to a guided demo, which opens on its first slide.
  import { route, href } from "../lib/router.svelte.js";
  import { openTour } from "../lib/tour.svelte.js";
  let missing = $state(false);
  $effect(() => {
    missing = false;
    openTour(route.tour).then((ok) => (missing = !ok));
  });
</script>

<main class="page">
  {#if missing}
    <h1>This tour isn't here</h1>
    <p class="muted">It may have been renamed, or your connection dropped.</p>
    <a class="button primary" href={href.home()}>Home</a>
  {:else}
    <p class="muted" role="status">Opening the tour…</p>
  {/if}
</main>
