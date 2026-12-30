<script>
  // Review: step through the slide's annotations one at a time, each
  // brought into view. When a slide review is running (slides tagged for
  // review, checked for pen marks and text), decide this slide too. What a
  // workflow asks about the slide comes first. Below,
  // the notes on the slide: the person's own, and what agents said.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { ui, act, drawn, selectedIds, pick, featureName, featureClass, isLocked, keys } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  import Notes from "./Notes.svelte";
  import SlideCheck from "./SlideCheck.svelte";
  import { checks, isBlind, waits } from "../lib/checks.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { api } from "../lib/api.js";
  import { PHI, summarizeSheet, PHI_DECIDE_WHERE } from "../lib/phi.js";
  import PhiChip from "./PhiChip.svelte";

  const currentSlide = $derived(ui.slides.find((s) => s.id === route.slide) ?? null);
  const phiStanding = $derived(currentSlide?.phi ?? null);
  const phiNeedsAttention = $derived(phiStanding === "flagged" || phiStanding === "contains_phi" || phiStanding === "blackouts_unchecked");
  let phiSummary = $state("");
  $effect(() => {
    const project = route.project;
    const slide = route.slide;
    const standing = phiStanding;
    phiSummary = "";
    if (!project || !slide || standing !== "flagged") return;
    let gone = false;
    api(`/projects/${encodeURIComponent(project)}/review/sheet?slide=${encodeURIComponent(slide)}`)
      .then((sheet) => {
        if (!gone) phiSummary = summarizeSheet(sheet);
      })
      .catch(() => {});
    return () => (gone = true);
  });

  // Outlines that the checks made are left out while someone judges them.
  const blind = $derived(isBlind(checks.list));
  // What waits comes first. Another check's results wait until the areas are judged.
  const asked = $derived(checks.list.filter((c) => !blind || c.items.some((i) => i.type === "areas")).sort((a, b) => waits(b) - waits(a)));
  const list = $derived(blind ? drawn() : ui.features);
  const sel = $derived(selectedIds());
  const i = $derived(list.findIndex((f) => sel.has(f.id)));
  const f = $derived(i >= 0 ? list[i] : null);
  // What was brought up here since the page was opened. A class says what an
  // annotation is called, not that anyone checked it.
  $effect(() => {
    if (f) ui.looked[f.id] = true;
  });
  const looked = $derived(list.filter((x) => ui.looked[x.id]).length);
  // To the next or the one before, near enough to judge it. With none
  // selected, that is the first or the last.
  const step = (d) => list.length && pick(list[i < 0 ? (d < 0 ? list.length - 1 : 0) : (i + d + list.length) % list.length], { close: true });

  let status = $state(null);
  const refresh = () => run("review.status").then((s) => (status = s)).catch(() => (status = null));
  $effect(() => {
    keys.slide;
    refresh();
  });
  const running = $derived(!!status && (status.queue ?? status.total ?? 0) > 0);
  const DECISIONS = [["clear", "Clear"], ["pen-mark", "Pen mark only"], ["text", "Text"], ["unsure", "Not sure"]];
  async function decide(d) {
    await act("review.decide", { decision: d });
    refresh();
  }
</script>
<div class="review">
  {#if phiNeedsAttention}
    <div class="phi-note" role="note" aria-label="Patient information (PHI)">
      <div class="line">
        <PhiChip standing={phiStanding} />
        <strong>Patient information (PHI)</strong>
      </div>
      <p class="facts">
        {#if phiStanding === "flagged"}
          {#if phiSummary}Flagged by the PHI check: {phiSummary}.{:else}{PHI.flagged.says}.{/if}
        {:else}
          {PHI[phiStanding]?.says ?? ""}
        {/if}
      </p>
      <p class="facts">{PHI_DECIDE_WHERE}</p>
    </div>
  {/if}
  {#if checks.error}<p class="error" role="alert">What workflows ask about this slide could not be read: {checks.error}</p>{/if}
  {#each asked as c (route.slide + c.workflow + c.step)}<SlideCheck project={route.project} slide={route.slide} step={c} />{/each}
  {#if blind && asked.length < checks.list.length}<p class="facts">Another check of this slide is shown once you have judged its areas.</p>{/if}
  <div class="line">
    <button class="icon" aria-label="Previous annotation" disabled={!list.length} onclick={() => step(-1)}><Icon name="left" /></button>
    <strong>{f ? `Annotation ${i + 1} of ${list.length}` : list.length ? `${list.length} annotation${list.length === 1 ? "" : "s"}` : "No annotations"}</strong>
    <button class="icon" aria-label="Next annotation" disabled={!list.length} onclick={() => step(1)}><Icon name="right" /></button>
  </div>
  {#if list.length}
    <div class="steps" aria-hidden="true">{#each list as x (x.id)}<i class={{ now: sel.has(x.id), yes: !!ui.looked[x.id] }}></i>{/each}</div>
    <p class="facts">{looked.toLocaleString()} of {list.length.toLocaleString()} looked at on this visit</p>
  {/if}
  {#if f}
    <p class="ask">{#if featureName(f) === featureClass(f)}This one{:else}<b>{featureName(f)}</b>{/if} {#if featureClass(f)}is labelled <b>{featureClass(f)}</b>{:else}has no class{/if}.</p>
    {#if isLocked(f)}
      <p class="facts">Is it right? It is locked, so it can't be changed. If it is wrong, say so in a note below.</p>
    {:else if ui.phone}
      <p class="facts">Is it right? If not, change it, then go on.</p>
      <button class="quiet" onclick={() => (ui.sheet = false)}>Change its class</button>
    {:else}
      <p class="facts">Is it right? Change its class on the right, or redraw it, then go on.</p>
    {/if}
  {:else if list.length}
    <button class="primary" onclick={() => step(1)}>Start with the first</button>
  {:else}
    <p class="facts">Draw annotations in Annotate, then step through them here.</p>
  {/if}

  <h3>Notes</h3>
  <Notes />

  {#if running}
    <h3>Slide review</h3>
    <p class="facts">{status.position ? `Slide ${status.position} of ${status.queue ?? status.total}` : ""}{status.remaining != null ? ` · ${status.remaining} left` : ""}</p>
    <div class="verdict">
      {#each DECISIONS as [d, n]}<button aria-pressed={status.decision === d} onclick={() => decide(d)}>{n}</button>{/each}
    </div>
    <div class="line">
      <button class="quiet" onclick={() => act("review.previous").then(refresh)}>Previous slide</button>
      <span class="grow"></span>
      <button class="quiet" onclick={() => act("review.next-undecided").then(refresh)}>Next undecided</button>
    </div>
  {/if}
</div>
