<script>
  // The selected annotation: its name, class, size, the cells inside it,
  // delete.
  import { ui, act, cellsWord, selectedFeature, featureName, featureClass, isLocked, size, pastEdge, pointsIn, classColor, hasCells, keys, setTask, QC_WORDS } from "../lib/shell.svelte.js";
  import { untrack } from "svelte";
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { canDetect, finding as cells } from "../lib/detection.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import { findings, mine, findingOf, keep } from "../lib/findings.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import Icon from "./Icon.svelte";
  let { close = false } = $props();
  const f = $derived(selectedFeature());
  let inside = $state(null);
  $effect(() => {
    const id = f?.id;
    keys.cells;
    inside = null;
    let gone = false;
    if (!id || !untrack(hasCells) || !f.geometry?.type?.includes("Polygon")) return;
    run("stats.summary", { scope: "annotation", columns: [] })
      .then((r) => gone || (inside = r))
      .catch(() => gone || (inside = null));
    return () => (gone = true);
  });
  // Who drew it: a catalog slide's outlines are their publisher's, whoever
  // put them in the project.
  const by = $derived(f?.properties?.catalogInfo?.maker ?? f?.properties?.patina?.author);
  const total = $derived(inside?.count ?? inside?.cells ?? 0);
  // Where the count isn't of the whole outline, because no run looked in all
  // of it.
  const short = $derived.by(() => {
    if (inside?.looked_in === "unsure") return "Cells may not have been looked for in all of this outline.";
    if (inside?.looked_in === "nowhere") return "Cells have not been looked for in this outline yet.";
    if (inside?.looked_in !== "part") return null;
    const share = Math.min(99, Math.max(1, Math.round(inside.looked_in_share * 100)));
    return `Cells were looked for in only about ${share}% of this outline.`;
  });
  function findRest() {
    cells.wanted = true;
    setTask("cells");
  }
  const top = $derived(
    Object.entries(inside?.classes ?? inside?.by_class ?? {})
      .map(([name, v]) => [name, typeof v === "number" ? v : v.count])
      .sort((a, b) => b[1] - a[1])
      .slice(0, 4),
  );
  const finding = $derived(f ? findingOf(f.id) : null);
  // The buttons under Annotate look the same, and are for the next shapes.
  const points = $derived(f ? pointsIn(f) : 0);
  // The point of the set that was picked by itself on the slide.
  const point = $derived(viewer.page?.slide?.point ?? null);
  // What the classes in the shares were made from.
  const from = $derived((inside?.classified_by ?? []).map((r) => {
    const by = `${r.measurement.replace("^2", "²")} at or above ${r.threshold.toLocaleString(undefined, { maximumSignificantDigits: 6 })}`;
    return `${r.above || "Unclassified"}: ${by}. ${r.below || "Unclassified"}: below it.`;
  }));
  // A finding picked before, to add this outline to.
  const other = $derived(!finding && mine.picked?.editable ? mine.picked : null);
  const toFinding = (id) => keep(id, { on: "slide", slide: route.slide, annotation: f.id });
  function rename(e) {
    const v = e.currentTarget.value.trim();
    if (v && v !== featureName(f)) act("objects.update", { id: f.id, name: v });
  }
</script>
{#if f}
  <div class="details">
    {#if viewOnly()}
      <div class="line"><h3 class="name">{featureName(f)}</h3></div>
    {:else}
      <div class="line"><input class="name" aria-label="Name" value={featureName(f)} onchange={rename} /></div>
    {/if}
    <div class="line"><p class="facts">{[size(f), by].filter(Boolean).join(" · ")}</p>
      {#if !viewOnly()}<button class="icon" aria-pressed={isLocked(f)} aria-label="Lock {featureName(f)}" title={isLocked(f) ? "Locked. Press to unlock" : "Lock, so that it can't be moved, changed or deleted"} onclick={() => act(isLocked(f) ? "objects.unlock" : "objects.lock", { ids: [f.id] })}><Icon name={isLocked(f) ? "lock" : "unlocked"} /></button>
      <button class="icon" aria-label="Delete {featureName(f)}" title="Delete" onclick={() => act("edit.delete", { ids: [f.id] })}><Icon name="trash" /></button>{/if}
      {#if close}<button class="icon" aria-label="Close" title="Deselect" onclick={() => act("objects.select", { ids: [] })}><Icon name="close" /></button>{/if}</div>
    {#if pastEdge(f)}<p class="facts">It runs past the slide's edge. The area is that of the part on the slide.</p>{/if}
    {#if viewOnly()}
      {#if featureClass(f)}<p class="facts"><i class="dot" style:background={classColor(featureClass(f))}></i> {(f.properties?.qc && QC_WORDS[featureClass(f)]) || featureClass(f)}</p>{/if}
    {:else}
    {#if points > 1 && !isLocked(f)}
      {#if point}<div class="line"><p class="facts grow">One of these points is picked.</p><button class="quiet" onclick={() => act("objects.remove-point")}>Remove this point</button></div>
      {:else if viewer.page?.slide?.tool === "points"}<p class="facts">To move or remove one point, {ui.phone ? "tap Stop drawing" : "press Esc"} first.</p>
      {:else}<p class="facts">Drag one point to move it. To remove it, {ui.phone ? "tap" : "click"} it first.</p>{/if}
    {/if}
    {#if isLocked(f)}<p class="facts">Locked: it can't be moved, changed or deleted.</p>{/if}
    <h3 class="of">{points > 1 ? `Class of these ${points.toLocaleString()} points` : "Class of this annotation"}</h3>
    <div class="chips" role="group" aria-label="Class">
      {#each ui.classes as k (k.name)}<button aria-pressed={featureClass(f) === k.name} onclick={() => act("objects.set-class", { class: featureClass(f) === k.name ? "" : k.name })}><i class="dot" style:background={classColor(k.name)}></i>{k.name}</button>{/each}
    </div>
    {/if}
    {#if f.properties?.qc}<p class="facts">Outlined by slide QC, Patina's automatic check.</p>{/if}
    {#if finding}<p class="facts"><i class="dot" style:background={finding.color}></i> Finding: {finding.name}</p>
    {:else if mine.here && findings.canAdd}
      <div class="tofinding">{#if other}<button class="add" onclick={() => toFinding(other.id)}><Icon name="link" size={15} />Add to {other.name}</button>{/if}<button class="add" onclick={() => toFinding(null)}><Icon name="plus" size={15} />Make it a finding</button></div>
    {/if}
    {#if inside && (total || short)}
      {#if inside.looked_in !== "nowhere"}<p class="big">{total.toLocaleString()} <small>{cellsWord(total)} inside</small>{#if short || inside.cautions?.length} <small class="warn">Caution, see below</small>{/if}</p>{/if}
      {#if short}
        <p class="facts caution" role="note">{short}</p>
        {#if canDetect() && !viewOnly()}<div class="line"><button class="quiet" onclick={findRest}>{inside.looked_in === "nowhere" ? "Find cells in it…" : "Find cells in all of it…"}</button></div>{/if}
      {/if}
      {#each inside.cautions ?? [] as c (c)}<p class="facts caution" role="note">{c}</p>{/each}
      <ul class="bars">{#each top as [name, n]}<li><span>{name || "Unclassified"}</span><i><b style:width="{(n / total) * 100}%" style:background={classColor(name)}></b></i><small>{Math.round((n / total) * 100)}%</small></li>{/each}</ul>
      {#each from as line (line)}<p class="facts">{line}</p>{/each}
    {/if}
  </div>
{/if}
