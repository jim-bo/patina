<script>
  // The project's slides: a strip along the bottom, or a list.
  import { route, href } from "../lib/router.svelte.js";
  import { thumbnail } from "../lib/api.js";
  import { ui, act } from "../lib/shell.svelte.js";
  let { strip = false, compare = false, done = () => {} } = $props();
  const go = (s) => { location.hash = href.slide(route.project, s.id).replace(/^#/, ""); done(); };
</script>
<ul class={strip ? "strip" : "slides"}>
  {#each ui.slides as s (s.id)}
    <li class={{ now: s.id === route.slide }}>
      <button aria-current={s.id === route.slide ? "true" : undefined} title={s.name} onclick={() => go(s)}>
        <img src={thumbnail(route.project, s.id)} alt="" loading="lazy" /><span><strong>{s.name}</strong>{#if s.stain || s.tags?.length}<small>{s.stain ?? s.tags.join(", ")}</small>{/if}</span></button>
      {#if compare && s.id !== route.slide}<button class="quiet" onclick={() => { act("compare.open", { slide: s.id }); ui.task = "compare"; done(); }}>Compare</button>{/if}
    </li>
  {/each}
</ul>
