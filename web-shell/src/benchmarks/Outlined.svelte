<script>
  // What a method outlined on one picture of nuclei: true and false positives,
  // and false negatives. The outlines download when the first picture shows.
  import { METHODS, picture } from "./data.js";
  let { organ } = $props();

  const outlines = import("./pictures.json").then((m) => m.default);
  const OF = { breast: { name: "Breast cancer", file: "breast", credit: "NuCLS, CC0." }, skin: { name: "Melanoma", file: "mel", credit: "PUMA, CC0.", part: true } };
  const LAYERS = [["good", "True positive", "#6dffd6"], ["bad", "False positive", "#ffc233"], ["miss", "False negative", "#fff"]];
  const ring = (x, y, r) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`;

  let hard = $state(false);
  let method = $state("stardist-he");
  let on = $state({ good: true, bad: true, miss: true });
  // Another tissue starts with every outline showing: one left hidden looks like a failure.
  $effect(() => {
    if (organ) on = { good: true, bad: true, miss: true };
  });
  const of = $derived(OF[organ]);
  const key = $derived(`${of.file}_${hard ? "h" : "t"}`);
</script>

<div class="seg" role="group" aria-label="Which image">
  <button aria-pressed={!hard} onclick={() => (hard = false)}>A typical image</button>
  <button aria-pressed={hard} onclick={() => (hard = true)}>A hard one</button>
</div>
<div class="seg" role="group" aria-label="Which method">
  {#each Object.entries(METHODS) as [id, m] (id)}<button aria-pressed={method === id} onclick={() => (method = id)}>{m.name}</button>{/each}
</div>
{#await outlines then all}
  {@const p = all[key]}
  {@const q = p[method]}
  <div class="pic">
    <img src={picture(`${key}.jpg`)} alt="{of.name}, H&E, with the outlines {METHODS[method].name} drew" style:aspect-ratio="{p.w} / {p.h}">
    <svg viewBox="0 0 {p.w} {p.h}" aria-hidden="true" fill="none">
      {#if on.good}<path d={q.good} stroke="#04211b" stroke-width="3.2" /><path d={q.good} stroke="#6dffd6" stroke-width="1.7" />{/if}
      {#if on.bad}<path d={q.bad} stroke="#2a1500" stroke-width="3.6" /><path d={q.bad} stroke="#ffc233" stroke-width="2.1" />{/if}
      {#if on.miss}{@const d = q.miss.map((i) => ring(...p.p[i], 9)).join("")}<path {d} stroke="#000" stroke-width="4.2" /><path {d} stroke="#fff" stroke-width="2.2" />{/if}
    </svg>
  </div>
  <div class="chips">
    {#each LAYERS as [id, name, colour] (id)}
      <button aria-pressed={on[id]} onclick={() => (on[id] = !on[id])}><svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true"><path d={id === "miss" ? ring(8, 8, 5.5) : "M3 8C3 3 13 2 13 8S3 13 3 8Z"} fill="none" stroke={colour} stroke-width="2.2" /></svg>{name}</button>
    {/each}
  </div>
  <p class="muted small">
    {hard ? "About one image in ten has a lower F1." : "About the median F1 of this dataset."}
    {METHODS[method].name} detected {q.n[0]} of {q.n[2]} annotated nuclei, with {q.n[1] - q.n[0]} false positives{of.part ? ", in the whole image; a part is shown" : ""}. Some false positives are nuclei without an annotation. {of.credit}
  </p>
{:catch}
  <p class="error" role="alert">The outlines didn’t load. Reload the page to try again.</p>
{/await}
