<script>
  import { m, SLIDES, slide, slideOf, fitView } from "../lib/state.svelte.js";
  const linked = $derived(slide().space === slideOf(m.other).space);
</script>
<div class="compare">
  <label>Compare with <select value={m.other} onchange={(e) => { m.other = e.target.value; m.view2 = fitView(m.other, m.stage.w / 2); }}>{#each SLIDES.filter((s) => s.id !== m.slide) as s}<option value={s.id}>{s.name}</option>{/each}</select></label>
  <div class="seg" role="group" aria-label="How to compare"><button aria-pressed={m.compare === "split" || !linked} onclick={() => (m.compare = "split")}>{m.phone ? "Stacked" : "Side by side"}</button><button aria-pressed={m.compare === "curtain" && linked} disabled={!linked} title={linked ? "" : "Only for slides that are lined up"} onclick={() => (m.compare = "curtain")}>Curtain</button></div>
  <p class="facts">{linked ? "Same section, so both move together." : "Different tissue, so each side moves on its own."}</p>
</div>
