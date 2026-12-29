<script>
  // One step of a workflow that a person answers about the slide on screen,
  // as the Mac app's window for it: why the slide is here, what was measured,
  // the questions, and on to the next slide that waits.
  import { tick } from "svelte";
  import { go, href, route } from "../lib/router.svelte.js";
  import { answer, checks, forget, isBlind, keep, loadChecks, unsaved, waiting, waits } from "../lib/checks.svelte.js";
  import { act, areaUm2, bring, classColor, clearSize, featureClass, qcOutlines, say, tell, ui } from "../lib/shell.svelte.js";
  import { isOn, viewer } from "../lib/viewer.svelte.js";
  import { lookAt } from "../lib/spot.js";
  import Icon from "./Icon.svelte";
  import JudgeAreas from "./JudgeAreas.svelte";
  let { project, slide, step } = $props();

  // Each check starts at its top, however far down the last one was read.
  let root = $state();
  $effect(() => {
    if (slide && route.check) root?.closest(".scroll")?.scrollTo(0, 0);
  });

  const words = (s) => s[0].toUpperCase() + s.slice(1);
  let given = $state({});
  let busy = $state(false);
  // What was measured again is looked at afresh.
  const kept = $derived(step.state === "stale" ? {} : $state.snapshot(step.answers));
  const key = $derived([project, slide, step.workflow, step.step].join("/"));
  $effect.pre(() => {
    given = structuredClone(unsaved(key) ?? kept);
  });
  const said = (a) => JSON.stringify(Object.entries(a).filter(([, v]) => !empty(v)).sort());
  const changed = $derived(said(given) !== said(kept));
  /// What is picked but not saved is still there on coming back to the slide.
  function pick(item, value) {
    given[item.id] = value;
    if (said(given) === said(kept)) forget(key);
    else keep(key, $state.snapshot(given), item.type === "areas");
  }
  // On a phone the reasons and Save open below the edge of the sheet.
  let last = $state();
  async function decide(item, value) {
    pick(item, value);
    await tick();
    last?.scrollIntoView({ block: "nearest", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  }

  const HERE = ["choice", "checklist", "text", "number", "areas"];
  const elsewhere = $derived(step.items.some((i) => !HERE.includes(i.type)));
  const choice = $derived(step.items.find((i) => i.type === "choice"));
  const verdict = $derived(choice && given[choice.id]);
  // The rest is asked once the main question is answered. A slide that is
  // accepted needs no reasons.
  const shown = $derived(step.items.filter((i) => i === choice || !choice || (verdict && !(i.type === "checklist" && verdict === "accept"))));
  const empty = (v) => v == null || v === "" || v.length === 0;
  const judged = (i) => (i.areas ?? []).every((a) => given[i.id]?.some((j) => j.area === a.area && (j.verdict !== "some" || j.markers?.length)));
  const ready = $derived(shown.every((i) => i.optional || (!empty(given[i.id]) && (i.type !== "areas" || judged(i)))));

  // Judged areas are folded away, so that they cover neither the slide nor
  // what the checks found on it.
  let reopened = $state(false);
  const folded = $derived(step.state === "done" && !changed && !reopened && step.items.some((i) => i.type === "areas"));

  // A step's name ends in a colon; with one step there is nothing to tell apart.
  const names = $derived(step.facts.filter((f) => f.endsWith(":")));
  const facts = $derived(step.facts.filter((f) => names.length > 1 || !f.endsWith(":")));
  const parts = (f) => {
    // A signer's own words may hold a colon.
    if (/^(Checked|Not checked|Changed since)\b/.test(f)) return [f, ""];
    const at = f.indexOf(": ");
    return at < 0 ? [f, ""] : [f.slice(0, at), f.slice(at + 2)];
  };

  // The measurements that slide QC also outlined, each with its outlines'
  // class: the figure says which colour that is, and shows the place.
  const CLASS = { Tissue: "Tissue", "Out of focus": "Out of focus", Folds: "Fold", "Under pen": "Pen", "Pieces too small to measure": "Ignored" };
  // None while areas are judged without knowing what was flagged.
  const outlines = $derived.by(() => {
    const by = {};
    if (isBlind(checks.list)) return by;
    for (const f of qcOutlines()) (by[featureClass(f)] ??= []).push(f);
    for (const k in by) by[k].sort((a, b) => (areaUm2(b) ?? 0) - (areaUm2(a) ?? 0));
    return by;
  });
  const anyShown = $derived(facts.some((f) => outlines[CLASS[parts(f)[0]]]));
  /// The outline zoomed to: { slide, name, i }.
  let seen = $state(null);
  const at = $derived(seen?.slide === slide ? seen : null);
  /// Zoom in on the largest outline of a measurement, then on the next.
  async function show(name) {
    const c = CLASS[name], list = outlines[c];
    const i = at?.name === name ? (at.i + 1) % list.length : 0;
    // Tissue is shown where nothing was flagged, to compare with.
    const but = c === "Tissue" ? ["Out of focus", "Fold", "Pen"].flatMap((k) => outlines[k] ?? []) : [];
    const view = lookAt(list[i], { mpp: viewer.page?.slide?.mpp, size: clearSize(), whole: c !== "Tissue" && c !== "Out of focus", but });
    if (!isOn("view.annotations")) await act("view.annotations", { on: true });
    if (!isOn("view.qc-outlines")) await act("view.qc-outlines", { on: true });
    if (view) await bring(view.center, view.zoom);
    seen = { slide, name, i };
  }
  async function wholeSlide() {
    await act("view.fit");
    seen = null;
  }

  const rest = $derived(waiting(project, step, slide));
  const before = $derived(checks.last?.workflow === step.workflow && checks.last.project === project && checks.last.slide !== slide ? checks.last : null);
  const answered = $derived(choice && step.answers[choice.id] ? words(step.answers[choice.id]) : "Answered");
  const by = $derived(step.agent ? `${step.by} (an agent)` : step.by);

  function flip(item, option) {
    const now = given[item.id] ?? [];
    pick(item, now.includes(option) ? now.filter((o) => o !== option) : [...now, option]);
  }
  let areas = $state();
  async function save() {
    busy = true;
    areas?.restore();
    const [at, name] = [slide, ui.slides.find((s) => String(s.id) === slide)?.name ?? "The slide"];
    const answers = Object.fromEntries(shown.map((i) => [i.id, given[i.id]]).filter(([, v]) => !empty(v)));
    try {
      await answer(project, at, step, answers);
      forget(key);
      reopened = false;
      const word = verdict ? words(verdict) : "Saved";
      checks.last = { project, workflow: step.workflow, slide: at, name, said: word };
      const next = waiting(project, step, at)[0];
      tell(`${name}: ${word}`);
      // Another slide may have been opened meanwhile.
      if (slide === at) {
        if (next) go(href.check(project, next.slide));
        else await loadChecks(project, at);
      }
    } catch (e) {
      say(e);
    }
    busy = false;
  }
</script>

{#snippet onward()}
  {#if waits(step)}{:else if rest.length}<a class="quiet" href={href.check(project, rest[0].slide)}>Next slide to check</a>{:else}<a class="quiet" href={href.work()}>Nothing left here. Back to Work</a>{/if}
  {#if !waits(step) && !rest.length && step.items.some((i) => i.type === "areas")}<a class="quiet" href={href.project(project)}>See what the check says</a>{/if}
{/snippet}

<section class="check" bind:this={root} aria-label={`${step.step_name}: ${step.workflow_name}`}>
  <p class="top"><b>{step.step_name}</b><small>{step.workflow_name}{#if waits(step)}{" · "}{rest.length ? `${rest.length} more after this one` : "the last one waiting for you"}{/if}</small>{#if at}<button class="quiet" onclick={wholeSlide}>Whole slide</button>{/if}</p>
  {#if step.state === "stale"}<p class="why">Measured again since {by} answered: check it again.</p>
  {:else if step.state === "done"}<p class="done">{answered} by {by}.{step.may_answer ? " You can still change it." : ""}</p>
  {:else if step.note}<p class="why">{step.note}</p>{/if}
  {#each step.outside as o (o)}<p class="why">{o}</p>{/each}
  {#if step.within}<p class="facts">Within this run's limits.</p>{/if}
  {#if facts.length}
    <dl>
      {#each facts as f, i (i)}{@const [name, value] = parts(f)}{@const list = outlines[CLASS[name]]}{#if value && list}<div class="seen"><dt><i class="dot" style:background={classColor(CLASS[name])}></i>{name}{at?.name === name && list.length > 1 ? `, ${at.i + 1} of ${list.length}` : ""}</dt><dd>{value}</dd><button aria-pressed={at?.name === name} aria-label={`Zoom in on ${name.toLowerCase()}`} title={`Outlined in this colour. Zoom in${list.length > 1 ? `, one of ${list.length} at a time` : ""}`} onclick={() => show(name)}><Icon name="search" size={16} /></button></div>{:else if value}<div><dt>{name}</dt><dd>{value}</dd></div>{:else}<div class="wide"><dt>{f}</dt></div>{/if}{/each}
    </dl>
  {/if}
  {#if folded}
    <button class="quiet back" onclick={() => (reopened = true)}>Look at the areas again</button>
    {@render onward()}
  {:else if reopened && !step.may_answer}
    {#each step.items.filter((i) => i.type === "areas") as item (item.id)}<JudgeAreas {item} {slide} value={given[item.id]} locked />{/each}
    {@render onward()}
  {:else if elsewhere}
    <p class="facts">This step is answered in the Mac app, connected to this server.</p>
  {:else if !step.may_answer}
    <p class="facts">Only this workflow's reviewers can answer.</p>
  {:else}
    {#each shown as item (item.id)}
      {#if item.type === "choice"}
        <div class="choices" role="group" aria-label={item.question}>
          {#each item.options as o (o)}<button aria-pressed={given[item.id] === o} onclick={() => decide(item, o)}>{words(o)}</button>{/each}
        </div>
      {:else if item.type === "areas"}
        {#key key}<JudgeAreas bind:this={areas} {item} {slide} value={given[item.id]} pick={(v) => pick(item, v)} />{/key}
      {:else if item.type === "checklist"}
        <p class="facts ask">{item.question}{item.optional ? " (optional)" : ""}</p>
        <div class="chips" role="group" aria-label={item.question}>
          {#each item.options as o (o)}<button aria-pressed={(given[item.id] ?? []).includes(o)} onclick={() => flip(item, o)}>{words(o)}</button>{/each}
        </div>
      {:else}
        <label>{item.question ?? words(item.id)}{item.optional ? " (optional)" : ""}<input type={item.type === "number" ? "number" : "text"} value={given[item.id] ?? ""} oninput={(e) => pick(item, item.type === "number" && e.target.value !== "" ? +e.target.value : e.target.value)} /></label>
      {/if}
    {/each}
    <div class="line" bind:this={last}>
      {#if shown.some((i) => i.type === "areas") && ready}<p class="facts">Saving is final: Patina then shows what it had flagged on this slide.</p>{/if}
      {#if verdict || !choice}<button class="solid" disabled={busy || !ready || (!changed && step.state === "done")} onclick={save}>{(verdict ? `Save “${words(verdict)}”` : "Save") + (rest.length && waits(step) ? ", then next slide" : "")}</button>{/if}
      {#if !waits(step) && changed}<span class="why">Not saved yet</span>{:else}{@render onward()}{/if}
    </div>
  {/if}
  {#if before}<a class="quiet back" href={href.check(project, before.slide)}>Back to {before.name} ({before.said})</a>{/if}
  {#if anyShown}<p class="facts">The dots are the colours of the outlines on the slide. Press a measurement to zoom in on it, and again for the next place.</p>{/if}
  {#if step.help}<p class="facts">{step.help}</p>{/if}
</section>

<style>
  .check { display: flex; flex-direction: column; align-items: stretch; gap: 9px; margin-top: -8px; padding-bottom: 12px; border-bottom: 1px solid var(--line); }
  .top { position: static; } .top button { margin: -8px 0 -8px auto; flex: none; }
  .top small { display: block; color: var(--soft); overflow-wrap: anywhere; }
  .why { color: #f0d68a; font-size: 13.5px; }
  .done { color: var(--acc); font-size: 13.5px; }
  dl { display: grid; grid-template-columns: 1fr 1fr; gap: 5px 8px; align-items: center; margin: 0; font-size: 13px; }
  dl div { padding: 0 8px; }
  dt { color: var(--soft); } dd { margin: 0; font-weight: 600; font-variant-numeric: tabular-nums; }
  .seen { position: relative; padding: 3px 30px 3px 8px; border-radius: 7px; box-shadow: inset 0 0 0 1px var(--line); } .seen .dot { margin-right: 6px; vertical-align: -1px; }
  .seen button { position: absolute; inset: 0; display: grid; justify-content: end; align-items: center; padding-right: 8px; border-radius: 7px; color: var(--soft); }
  .seen button:hover { color: var(--text); } .seen button[aria-pressed="true"] { color: var(--acc); box-shadow: inset 0 0 0 1.5px var(--acc); }
  .wide { grid-column: 1 / -1; }
  .choices { display: grid; grid-auto-flow: column; grid-auto-columns: 1fr; gap: 6px; }
  /* The answer stays in sight above what is measured and below, however far
     the rest is scrolled. */
  .choices { position: sticky; top: 0; bottom: 0; z-index: 1; padding: 4px 0; margin: -4px 0; background: var(--panel); }
  .choices button { min-height: 44px; background: var(--raise); border-radius: 8px; font-weight: 600; }
  .choices button:hover { background: #373c40; }
  .choices button[aria-pressed="true"] { background: var(--acc); color: #0c1a17; }
  label { display: grid; gap: 5px; color: var(--soft); font-size: 13px; }
  input { background: var(--raise); border: 1px solid var(--line); border-radius: 7px; padding: 8px; color: var(--text); width: 100%; font-size: 16px; }
  .ask { margin-bottom: -4px; }
  .line { flex-wrap: wrap; scroll-margin-bottom: 12px; }
  .solid { min-height: 44px; } .solid:disabled { opacity: .5; }
  .back { align-self: start; overflow-wrap: anywhere; }
  a.quiet { display: inline-flex; align-items: center; }
</style>
