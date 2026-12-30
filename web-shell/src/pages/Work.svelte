<script>
  // Work: notes that mention the person, the cases handed to them in review
  // workflows, what else waits for them, and agents' findings to look at. Each opens its slide.
  import { href } from "../lib/router.svelte.js";
  import { work } from "../lib/places.svelte.js";
  let all = $state(false);

  // The words of the Mac app (stage_label in patina-app's work_ui.rs): runs
  // other than PHI review have a template.
  const STAGE = { check: "Waiting for the PHI check", review: "To review", sent_back: "Sent back", second_look: "Second look", second_check: "Second check", signed_off: "Signed off" };
  const RUN = { ...STAGE, check: "Waiting for automatic steps", review: "To check", signed_off: "Done" };
  const stage = (i) => (i.template ? RUN : STAGE)[i.stage] ?? i.stage;
  const done = (i) => i.stage === "signed_off" || (i.role !== "second_check" && i.stage === "second_check");
  const mine = $derived(work.mine);
  const open = $derived((mine?.items ?? []).filter((i) => !done(i)));
  const finished = $derived((mine?.items ?? []).filter(done));
  const shown = $derived(all ? [...open, ...finished] : open);
  const empty = $derived(mine && !mine.items.length && !mine.tasks?.length && !mine.notes?.length && !mine.mentions?.length);
  // A step whose case is listed above has its row there, as in the Mac app.
  const listed = (t) => (mine?.items ?? []).some((i) => i.workflow === t.workflow && i.project === t.project && i.slides.some((s) => s.id === t.slide));
  const tasks = $derived((mine?.tasks ?? []).filter((t) => !listed(t)));
  const phi = $derived((mine?.items ?? []).some((i) => !i.template));

  // An automatic step that failed waits for a person: nothing is running.
  // The project's page has the run, with every scan it failed on.
  const failed = (i) => i.slides.filter((s) => s.problem);
  const stuck = (i) => i.stage === "check" && failed(i).length > 0;
  const problem = (i) => {
    const f = failed(i);
    if (!f.length) return "";
    const one = i.slides.length > 1 ? `${f[0].name}: ${f[0].problem}` : f[0].problem;
    return f.length > 1 ? `${one} (and ${f.length - 1} more)` : one;
  };
  const caseLink = (i) => {
    if (stuck(i)) return href.project(i.project);
    const s = i.next ?? i.slides[0];
    return s ? (i.template ? href.check : href.unit)(i.project, s.id) : href.project(i.project);
  };
  const due = (d) => {
    const at = new Date(`${d}T00:00:00`);
    return Number.isNaN(+at) ? d : at.toLocaleDateString(undefined, { dateStyle: "medium" });
  };
  const when = (at) => (at ? new Date(at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : "");
  const waits = (t) =>
    [t.proposed && `${t.proposed} finding${t.proposed === 1 ? "" : "s"} to review`, t.questions && `${t.questions} question${t.questions === 1 ? "" : "s"} to answer`].filter(Boolean).join(", ");
</script>

{#snippet row(to, name, about, state, problem = "")}
  <li>
    <a href={to}>
      <span class="grow"><strong>{name}</strong><small class="muted">{about}</small>{#if problem}<small class="error">{problem}</small>{/if}</span>
      <span class="state" class:error={!!problem}>{state}</span>
    </a>
  </li>
{/snippet}

<main class="page">
  <h1>Work</h1>
  {#if work.error}
    <p class="error" role="alert">{work.error}</p>
  {:else if !mine}
    <p class="muted" role="status">Loading your work…</p>
  {:else if empty}
    <p class="muted">Nothing is waiting for you. Notes that mention you and cases that a review workflow hands you show here.</p>
  {:else}
    {#if mine.mentions?.length}
      <section aria-labelledby="mentions-h">
        <h2 id="mentions-h">Mentions</h2>
        <ul class="work">
          {#each mine.mentions as m (`${m.project} ${m.slide} ${m.note}`)}
            {@render row(href.note(m.project, m.slide, m.note), `${m.by}: ${m.text}`, [m.project_name, m.case, m.slide_name].filter(Boolean).join(" · "), when(m.at))}
          {/each}
        </ul>
        <p class="muted small">A mention goes from here once you reply or someone resolves the note.</p>
      </section>
    {/if}
    {#if mine.items.length}
      <section aria-labelledby="cases-h">
        <h2 id="cases-h">Cases</h2>
        {#if !shown.length}<p class="muted">Every case handed to you is done.</p>{/if}
        <ul class="work">
          {#each shown as i (`${i.project} ${i.workflow} ${i.case} ${i.role}`)}
            {@render row(caseLink(i), i.case, [i.project_name, i.workflow_name, `${i.done} of ${i.total} ${i.slides[0]?.id.startsWith("study:") ? "scans" : "slides"} done`, i.due && `due ${due(i.due)}`].filter(Boolean).join(" · "), stuck(i) ? "Automatic step failed" : stage(i), problem(i))}
          {/each}
        </ul>
        {#if finished.length}<button class="ghost" onclick={() => (all = !all)}>{all ? "Hide finished cases" : `Show ${finished.length} finished`}</button>{/if}
        {#if phi}<p class="muted small">Here you can look at the slides. Their PHI decision sheets are in the Mac app.</p>{/if}
      </section>
    {/if}
    {#if tasks.length}
      <section aria-labelledby="tasks-h">
        <h2 id="tasks-h">Steps waiting for you</h2>
        <ul class="work">
          {#each tasks as t (`${t.project} ${t.workflow} ${t.slide} ${t.step}`)}
            {@render row(href.check(t.project, t.slide), t.slide_name, [t.project_name, t.workflow_name, t.case, t.due && `due ${due(t.due)}`].filter(Boolean).join(" · "), t.step_name)}
          {/each}
        </ul>
      </section>
    {/if}
    {#if mine.notes?.length}
      <section aria-labelledby="notes-h">
        <h2 id="notes-h">From agents</h2>
        <ul class="work">
          {#each mine.notes as n (`${n.project} ${n.slide}`)}
            {@render row(href.slide(n.project, n.slide), n.slide_name, [n.project_name, n.case].filter(Boolean).join(" · "), waits(n.notes))}
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</main>

<style>
  .work { list-style: none; padding: 0; margin: 0 0 12px; display: grid; gap: 8px; }
  .work a { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 16px; padding: 12px 14px; min-height: 44px; text-decoration: none; background: var(--panel); border: 1px solid var(--line); border-radius: 10px; }
  .work a:hover { border-color: var(--accent); }
  .grow { flex: 1 1 260px; overflow: visible; overflow-wrap: anywhere; }
  small { display: block; }
  .state { font-size: 14px; }
  .state:not(.error) { color: #f0d68a; }
</style>
