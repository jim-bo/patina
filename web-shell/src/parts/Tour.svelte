<script>
  // A guided demo's card, and the ring round what to press (lib/tour.svelte.js).
  import { route, href } from "../lib/router.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import { tour, isGuide, begin, end, again, next, doIt, step, acts, last, reads, target } from "../lib/tour.svelte.js";
  import Icon from "./Icon.svelte";

  // It runs for as long as one of its slides is open.
  const of = $derived(route.name === "viewer" && viewer.status === "ready" && isGuide(route.project) ? route.project : null);
  $effect(() => {
    if (!of) return;
    begin(of);
    return end;
  });

  const s = $derived(step());
  const done = $derived(tour.phase !== "waiting");
  /// `**bold**` in the demo's text names a control.
  const parts = (text) => (text ?? "").split("**").map((t, i) => [t, i % 2 === 1]);

  // The ring follows the control: cards scroll, fold and slide in.
  let ring = $state(null);
  let brought = null;
  $effect(() => {
    if (!tour.guide || tour.folded) return void (ring = null);
    let frame;
    const follow = () => {
      frame = requestAnimationFrame(follow);
      const root = document.querySelector(".vw")?.getBoundingClientRect();
      const e = target();
      let box = null;
      if (e && root) {
        // A row's own label is easier to see than the tick in it.
        const r = (e.type === "checkbox" ? e.closest("label") : e).getBoundingClientRect();
        box = { x: r.x - root.x - 5, y: r.y - root.y - 5, w: r.width + 10, h: r.height + 10, round: 10 };
        const key = `${tour.step} ${e.textContent}`;
        if (brought !== key) {
          brought = key;
          // The phone's tabs lie over the foot of its sheet.
          e.scrollIntoView({ block: ui.phone ? "center" : "nearest" });
        }
      } else if (tour.spot && root) {
        const c = document.getElementById("patina").getBoundingClientRect();
        box = { x: c.x - root.x + tour.spot[0] - 34, y: c.y - root.y + tour.spot[1] - 34, w: 68, h: 68, round: 34 };
      }
      if (JSON.stringify(box) !== JSON.stringify(ring)) ring = box;
    };
    follow();
    return () => cancelAnimationFrame(frame);
  });
</script>

{#snippet words(text)}{#each parts(text) as [t, bold]}{#if bold}<b>{t}</b>{:else}{t}{/if}{/each}{/snippet}

{#if tour.guide && s}
  {#if ring}<div class="tour-ring" aria-hidden="true" style:left="{ring.x}px" style:top="{ring.y}px" style:width="{ring.w}px" style:height="{ring.h}px" style:border-radius="{ring.round}px"></div>{/if}
  {#if tour.folded}
    <button class="float tour shut" onclick={() => (tour.folded = false)}><Icon name={ui.phone ? "down" : "up"} size={16} />Show the tour <small>step {tour.step + 1} of {tour.guide.steps.length}</small></button>
  {:else}
    <section class="float tour" aria-label="Guided tour">
      <div class="line">
        <small>{tour.guide.title}</small><span class="grow"></span>
        <small>{tour.step + 1} of {tour.guide.steps.length}</small>
        <button class="icon" aria-label="Fold the tour away" title="Fold away" onclick={() => (tour.folded = true)}><Icon name={ui.phone ? "up" : "down"} /></button>
      </div>
      <div class="steps" aria-hidden="true">{#each tour.guide.steps as _, i}<i class={{ yes: i < tour.step || (i === tour.step && done) }}></i>{/each}</div>
      <div class="scroll words" aria-live="polite">
        <h2>{s.title}</h2>
        {#if tour.phase === "wrong"}
          <p>This isn't what the tour expected. {s.expect_say}</p>
        {:else if done}
          <p>{@render words(s.see || "Done.")}</p>
        {:else}
          {#if s.say}<p>{@render words(s.say)}</p>{/if}
          {#if s.do}<p class="todo">{@render words(s.do)}</p>{/if}
          {#if reads(s) && s.see && acts(s)}<p>Look for: {@render words(s.see)}</p>{/if}
          {#if tour.stuck}<p>That didn't work here. You can go on without it.</p>{/if}
        {/if}
      </div>
      <div class="line">
        {#if last()}
          <a class="solid" href={href.home()}>Open a real case</a>
          <a class="quiet" href="/guides/">Other demos</a>
          <button class="quiet" disabled={tour.busy} onclick={again}>Start again</button>
        {:else if done || reads(s) || tour.stuck}
          <button class="solid" onclick={next}>Next</button>
        {:else}
          <button class="quiet does" disabled={tour.busy} onclick={doIt}>{tour.busy ? "Doing it…" : "Do it for me"}</button>
        {/if}
      </div>
    </section>
  {/if}
{/if}
