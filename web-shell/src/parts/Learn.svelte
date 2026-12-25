<script>
  // Learn Patina, as on the Mac app's Home: the demos to click through here,
  // and the recordings of all of them.
  import { href } from "../lib/router.svelte.js";
  import { tours, loadTours } from "../lib/tour.svelte.js";
  $effect(() => void loadTours());
</script>

{#if tours.list.length}
  <section aria-labelledby="learn-h">
    <h2 id="learn-h">Learn Patina</h2>
    <ul class="cards">
      {#each tours.list as t (t.id)}
        <li>
          <a class="card" href={href.tour(t.id)}>
            <img class="cover" src="/guides/{t.id}.jpg" alt="" loading="lazy" />
            <span class="body"><strong>{t.title}</strong><span class="muted small">Try it yourself · {t.minutes} min</span><span class="muted small">{t.about}</span></span>
          </a>
        </li>
      {/each}
    </ul>
    <p><a href="/guides/">Watch all the demos</a></p>
  </section>
{/if}
