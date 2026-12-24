<script>
  // What slide QC, the automatic check, outlined on this slide: said in
  // words, counted by kind, and used to black out the background.
  import { act, qcOutlines, QC_WORDS, featureClass, classColor, areaUm2, areaText } from "../lib/shell.svelte.js";
  import { isOn } from "../lib/viewer.svelte.js";
  const shown = $derived(isOn("view.qc-outlines") && isOn("view.annotations"));
  const kinds = $derived.by(() => {
    const by = new Map();
    for (const f of qcOutlines()) {
      const c = featureClass(f), k = by.get(c) ?? { c, n: 0, um2: 0 };
      k.n += 1;
      k.um2 += areaUm2(f) ?? 0;
      by.set(c, k);
    }
    return [...by.values()].sort((a, b) => b.um2 - a.um2);
  });
</script>
<p class="facts">Patina's automatic check of the slide: where the tissue is and what may spoil it. Not drawn by a person, and it can be wrong.</p>
{#if shown}
  <ul class="kinds" aria-label="Slide QC outlines">
    {#each kinds as k (k.c)}<li><i class="dot" style:background={classColor(k.c)}></i><span>{QC_WORDS[k.c] ?? k.c}{k.n > 1 ? ` (${k.n})` : ""}</span><small>{areaText(k.um2)}</small></li>{/each}
  </ul>
{/if}
{#if kinds.some((k) => k.c === "Tissue")}
  <label class="check" title="On screen only: the slide keeps every pixel. Pale tissue such as fat can be hidden too."><input type="checkbox" checked={isOn("view.qc-blackout")} onchange={(e) => act("view.qc-blackout", { on: e.currentTarget.checked })} /> Black out the background</label>
  {#if isOn("view.qc-blackout")}<label class="check"><input type="checkbox" checked={isOn("view.qc-blackout-flagged")} onchange={(e) => act("view.qc-blackout-flagged", { on: e.currentTarget.checked })} /> Black out flagged areas too</label>{/if}
{/if}
