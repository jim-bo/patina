<script>
  // Step through the regions one by one and decide.
  import { m, list, selected, select, slide } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
  const i = $derived(list().findIndex((a) => a.id === m.selected)), a = $derived(selected());
  const done = $derived(list().filter((x) => m.verdicts[x.id]).length);
  const step = (d) => list().length && select(list()[(i + d + list().length) % list().length].id);
  function say(v) { m.verdicts[a.id] = v; const next = list().find((x) => !m.verdicts[x.id]); if (next) select(next.id); }
</script>
<div class="review">
  <div class="line"><button class="icon" aria-label="Previous annotation" onclick={() => step(-1)}><Icon name="left" /></button><strong>{a ? `Annotation ${i + 1} of ${list().length}` : "Pick an annotation"}</strong><button class="icon" aria-label="Next annotation" onclick={() => step(1)}><Icon name="right" /></button></div>
  <div class="steps" aria-hidden="true">{#each list() as x}<i class={[m.verdicts[x.id], { now: x.id === m.selected }]}></i>{/each}</div>
  {#if a}<p class="ask">Is <b>{a.name}</b> outlined and labelled correctly as <b>{a.cls}</b>?</p>
    <div class="verdict">{#each [["yes", "Yes"], ["unsure", "Not sure"], ["no", "No"]] as [v, n]}<button aria-pressed={m.verdicts[a.id] === v} onclick={() => say(v)}>{n}</button>{/each}</div>{/if}
  <p class="facts">{done === list().length && done ? `All ${done} checked on ${slide().name}.` : `${done} of ${list().length} checked.`}</p>
</div>
