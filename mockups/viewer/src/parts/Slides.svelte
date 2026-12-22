<script>
  import { m, SLIDES, openSlide, DATA, setMode, slide } from "../lib/state.svelte.js";
  let { strip = false, compare = false, done = () => {} } = $props();
</script>
<ul class={strip ? "strip" : "slides"}>
  {#each SLIDES as s}
    <li class={{ now: s.id === m.slide }}><button aria-current={s.id === m.slide ? "true" : undefined} onclick={() => { openSlide(s.id); done(); }}>
      <img src={DATA + s.thumb} alt="" /><span><strong>{s.name}</strong><small>{s.stain}</small></span></button>
      {#if compare && s.id !== m.slide}<button class="quiet" onclick={() => { m.other = s.id; setMode("compare"); done(); }}>Compare</button>{/if}</li>
  {/each}
</ul>
