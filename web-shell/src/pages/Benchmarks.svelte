<script>
  // Benchmarks: how the methods in Patina score against reference annotations.
  // To read only, for now. planning/designs/benchmarks-page.md has the rest.
  import { route, href } from "../lib/router.svelte.js";
  import { bench } from "../lib/benchmarks.svelte.js";
  import { results } from "../benchmarks/data.js";
  import Overview from "../benchmarks/Overview.svelte";
  import Task from "../benchmarks/Task.svelte";
  import "../benchmarks/benchmarks.css";

  const task = $derived(results.tasks[route.bench.task]);
  $effect.pre(() => {
    bench.title = task?.name ?? "Not found";
  });
  // A task opens at its top, wherever the list had been scrolled to.
  $effect(() => {
    if (route.bench.task) window.scrollTo(0, 0);
  });
</script>

<main class="page bench">
  {#if task}
    {#key route.bench.task}<Task id={route.bench.task} />{/key}
  {:else if route.bench.task}
    <h1>No such benchmark</h1>
    <p><a href={href.bench()}>See all benchmarks</a></p>
  {:else}
    <Overview />
  {/if}
  <footer class="muted small">No pathologist or radiologist has reviewed these results. For research use only, not for diagnosis.</footer>
</main>
