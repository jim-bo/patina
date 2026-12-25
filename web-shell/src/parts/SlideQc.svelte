<script>
  // What slide QC, the automatic check, outlined on this slide: said in
  // words, counted by kind, and used to hide the background.
  import { act, qcOutlines, QC_WORDS, featureClass, classColor, areaUm2, areaText } from "../lib/shell.svelte.js";
  import { viewer, isOn } from "../lib/viewer.svelte.js";
  const shown = $derived(isOn("view.qc-outlines") && isOn("view.annotations"));
  const fill = $derived(viewer.page?.slide?.background_fill);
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
<p class="facts">Patina's automatic check of the slide: where the tissue is and which artefacts it has. Not drawn by a person, and it can be wrong.</p>
{#if shown}
  <ul class="kinds" aria-label="Slide QC outlines">
    {#each kinds as k (k.c)}<li><i class="dot" style:background={classColor(k.c)}></i><span>{QC_WORDS[k.c] ?? k.c}{k.n > 1 ? ` (${k.n})` : ""}</span><small>{areaText(k.um2)}</small></li>{/each}
  </ul>
{/if}
{#if kinds.some((k) => k.c === "Tissue")}
  <label class="check" title="On screen only: the slide keeps every pixel. Pale tissue such as fat can be hidden too."><input type="checkbox" checked={isOn("view.qc-blackout")} onchange={(e) => act("view.qc-blackout", { on: e.currentTarget.checked })} /> Hide the background</label>
  {#if isOn("view.qc-blackout")}
    <div class="habit">Cover it in
      <div class="seg" role="group" aria-label="Cover the background in">
        {#each [["white", "White"], ["black", "Black"]] as [c, name] (c)}<button aria-pressed={fill === c} onclick={() => fill !== c && act("view.qc-fill", { colour: c })}>{name}</button>{/each}
      </div>
    </div>
    <label class="check" title="Out of focus, folded or marked with pen. Often wrong or missing."><input type="checkbox" checked={isOn("view.qc-blackout-flagged")} onchange={(e) => act("view.qc-blackout-flagged", { on: e.currentTarget.checked })} /> Hide flagged areas too, in grey</label>
  {/if}
{/if}
