<script>
  // Where a project's patient data comes from: its tables, the tables that
  // its public studies published, and one's own file. Every change can be
  // undone; nothing is added before it says what it would add.
  import { org } from "../lib/organise.svelte.js";
  import * as d from "../lib/patients.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import Dialog from "./Dialog.svelte";
  import Organise from "./Organise.svelte";
  let { start = "tables", may, onclose, distances = null, groups = null, show = null } = $props();
  const { pts, many } = d;
  // svelte-ignore state_referenced_locally
  let step = $state(start);
  let failed = $state(null);
  const safe = (url) => (/^https?:\/\//.test(url ?? "") ? url : null);

  // ---- published tables ----
  let offers = $state(null);
  let picked = $state([]);
  async function look() {
    [step, failed, offers] = ["published", null, null];
    try {
      offers = (await d.planPublished()).tables;
      picked = offers.filter((o) => o.plan).map((o) => o.table);
    } catch (e) {
      [failed, offers] = [e.message, []];
    }
  }
  if (step === "published") look();

  // ---- a file ----
  let file = $state(null);
  let name = $state("");
  let plan = $state(null);
  let fields = $state([]);
  async function choose(e) {
    const f = e.currentTarget.files[0];
    if (!f) return;
    [failed, plan] = [null, null];
    if (/\.xlsx?$/i.test(f.name)) return (failed = "This is a spreadsheet. Save it as CSV first, or import it in the Mac app.");
    file = await f.text();
    name = f.name.replace(/\.[^.]+$/, "");
    try {
      [plan, known] = await Promise.all([d.planImport({ name, text: file }), d.readFields()]);
      // Suggested, and nothing more: a person says which are right.
      fields = plan.suggested.map((s) => ({ ...s, on: !s.unfit }));
    } catch (err) {
      failed = err.message;
    }
  }
  // A column that nobody could guess, matched by hand.
  let known = $state([]);
  let other = $state({ source: "", field: "" });
  const free = $derived((plan?.headers ?? []).filter((h) => !fields.some((f) => f.source === h)));
  async function match() {
    failed = null;
    try {
      const p = await d.planImport({ name, text: file, columns: [$state.snapshot(other)] });
      fields.push({ ...p.columns[0], on: true });
      other = { source: "", field: "" };
    } catch (e) {
      failed = e.message;
    }
  }
  const column = ({ source, field, detail, values, scale }) => ({ source, field, detail, values, scale });
  const send = () => d.importTable({ name: name.trim(), text: file, columns: fields.filter((f) => f.on).map(column) });

  /// Two columns can fill one field, such as clinical and pathologic stage.
  const fieldsOf = (columns) => [...new Map(columns.map((c) => [c.field, c.label])).values()];

  // ---- the cells on the slides ----
  let within = $state("");
  let job = $state(null);
  let counted = $state(null);
  let box = $state(null);
  let settingCase = $state(null);
  let cased = $state(false);
  const noCase = (l) => /no case/i.test(l.why ?? "");
  const slideFor = (l) => ui.slides.find((s) => String(s.id) === String(l.slide)) ?? { id: l.slide, name: l.name, metadata: [], case: null };
  const uncasedLeft = $derived((counted?.left_out ?? []).filter(noCase).map(slideFor).filter((s) => !s.case));
  const uncasedSlides = $derived(ui.slides.filter((s) => !s.case));
  const sayDistances = (s) => [
    s.from && `${s.from} to the nearest ${s.to}, neighbours within ${s.radius_um} µm`,
    s.border && `bands of ${s.band_um} µm along the border of ${s.border}`,
  ].filter(Boolean).join(", and ") + (s.within ? `, inside outlines of ${s.within}` : "");
  // New groups for all slides, or those of the open slide on the others.
  let again = $state(false);
  // svelte-ignore state_referenced_locally
  let fresh = $state({ near: groups?.near, groups: groups?.groups });
  const what = () => (groups ? { groups: again ? { like: groups.like, within: groups.within } : { ...fresh, within: groups.within } } : distances ? { distances } : { within });
  async function count() {
    failed = null;
    const ok = await went(d.countCells(what(), (j) => (job = j), (r) => (counted = r)));
    job = null;
    if (ok) {
      cased = false;
      step = "counted";
    }
    // What came of it is still to be read.
    return false;
  }
  const went = async (work) => (await work) || ((failed = org.error), (org.error = null), false);
</script>

{#snippet wrong()}{#if failed}<p class="error" role="alert">{failed}</p>{/if}{/snippet}
{#snippet origin(o)}<small>{o.licence || "Licence not stated"}{#if safe(o.page)}{" · "}<a href={o.page} target="_blank" rel="noopener">Source</a>{/if}</small>{/snippet}

{#if step === "published"}
  <Dialog title="Add published patient data" wide action={offers?.some((o) => o.plan) ? "Add" : null} cancel={offers?.some((o) => o.plan) ? "Cancel" : "Close"} ready={picked.length > 0} onsubmit={() => went(d.addPublished($state.snapshot(picked)))} {onclose}>
    {#if !offers}<p class="muted" role="status">Asking the publishers…</p>{/if}
    {#each offers ?? [] as o (o.table)}
      <div class="offer">
        <label class="pick"><input type="checkbox" value={o.table} bind:group={picked} disabled={!o.plan} /><span><strong>{o.name}</strong>{@render origin(o)}</span></label>
        {#if o.plan}
          {@const fields = fieldsOf(o.plan.columns)}
          <p>{many(o.plan.matched, "patient")} of this project {o.plan.matched === 1 ? "is" : "are"} in it{o.plan.without_row.length ? `, ${o.plan.without_row.length} not` : ""}. {many(fields.length, "field")} can be compared with other studies{fields.length ? `: ${fields.join(", ")}` : ""}.</p>
        {:else}<p class="error">{o.error}</p>{/if}
        {#if o.notes?.length}<ul>{#each [o.notes].flat() as n (n)}<li>{n}</li>{/each}</ul>{/if}
        {#if o.citation}<p class="muted small">Cite: {o.citation}</p>{/if}
      </div>
    {/each}
    {@render wrong()}
  </Dialog>
{:else if step === "file"}
  <Dialog title="Import a table of patients" wide action="Import" ready={plan?.matched > 0 && !!name.trim()} onsubmit={() => went(send())} {onclose}>
    <p class="muted">A CSV, TSV or cBioPortal file with a row for each patient or sample. One column has to name the patient exactly as the slides' case or the scans' Patient ID does.</p>
    <label>File<input type="file" accept=".csv,.tsv,.txt,.xlsx,.xls" onchange={choose} /></label>
    {#if plan}
      <label>Name<input bind:value={name} maxlength="200" required /></label>
      <p><strong>{plan.matched} of {many(plan.patients, "patient")}</strong> in the file {plan.matched === 1 ? "is" : "are"} in this project, matched by {plan.patient_column}.</p>
      {#each plan.warnings as w (w)}<p class="warn">{w}</p>{/each}
      <h3>Compare with other studies</h3>
      <p class="muted small">{fields.length ? "These columns look like fields that every study is compared by. Untick any that mean something else." : "No column looks like a field that studies are compared by."} Only matched columns are charted. The others are kept too, for the patient's page.</p>
        {#each fields as f (f.source)}
          <label class="pick"><input type="checkbox" bind:checked={f.on} /><span>{f.source} is {f.label}{f.detail ? ` (${f.detail})` : ""}<small>{many(f.fits, "row")} can be compared{f.missing ? `, ${f.missing} not stated` : ""}{f.unfit ? `, ${f.unfit} can't be, such as ${f.unfit_values.slice(0, 3).join(", ")}` : ""}</small></span></label>
        {/each}
      {#if free.length}
        <div class="match">
          <label>Another column<select aria-label="Another column" bind:value={other.source}><option value="">Choose…</option>{#each free as h (h)}<option>{h}</option>{/each}</select></label>
          <label>is<select aria-label="The field it is" bind:value={other.field}><option value="">Choose…</option>{#each known as f (f.id)}<option value={f.id}>{f.label}{f.unit ? ` (${f.unit})` : ""}</option>{/each}</select></label>
          <button type="button" disabled={!other.source || !other.field} onclick={match}>Match</button>
        </div>
      {/if}
    {/if}
    {@render wrong()}
  </Dialog>
{:else if step === "cells"}
  <Dialog title={groups ? "Group cells on every slide" : distances ? "Measure distances on every slide" : "Count cells on slides"} wide action={groups ? "Group" : distances ? "Measure" : "Count"} cancel={job ? "Close" : "Cancel"} onsubmit={count} {onclose}>
    {#if groups}
    <p class="muted">Puts the cells already detected on every slide in groups by the classes of the cells around them, and the share of each group beside its patient's data. It detects no new cells, and leaves the groups kept on this slide as they are.</p>
    <label class="pick"><input type="radio" bind:group={again} value={false} disabled={!!job} /><span>New groups, learned on all slides together<small>Each slide counts the same, however many cells it has</small></span></label>
    {#if !again}<div class="match under"><label>Nearest cells, itself among them<input type="number" min="3" max="100" step="1" required bind:value={fresh.near} disabled={!!job} /></label><label>Groups (2 to 12)<input type="number" min="2" max="12" step="1" required bind:value={fresh.groups} disabled={!!job} /></label></div>{/if}
    <label class="pick"><input type="radio" bind:group={again} value={true} disabled={!!job} /><span>The {d.groupsTitle(groups.like)}<small>Surroundings that no cell of that slide has go to the nearest of its groups</small></span></label>
    {#if groups.within}<p class="muted small">Only cells in outlines of {groups.within}.</p>{/if}
    {:else if distances}
    <p class="muted">Measures {sayDistances(distances)} on each slide of the project that has cells, and puts the numbers beside its patient's data. It detects no new cells, and leaves the result kept on this slide as it is.</p>
    <p class="muted small">A slide without these classes or outlines is left out, and you are told why.</p>
    {:else}
    <p class="muted">Puts the cells already detected on each slide beside its patient's data: how many there are, the share of each class, and how many per mm². It detects no new cells.</p>
    <label>Which cells<select bind:value={within} disabled={!!job}><option value="">All detected cells of a slide</option>{#each pts.outlined ?? [] as c (c)}<option value={c}>Only those in outlines of {c}</option>{/each}</select></label>
    <p class="muted small">{within ? "Overlapping outlines are counted once. There is no number per mm² where the cells were not searched for in all of the outlines." : "A slide searched as a whole has bare glass on it, so it gets no number per mm². Choose a class of outline to compare densities."}</p>
    {/if}
    {#if job}<p role="status">{job.state === "queued" ? "Waiting for another job on the server to end…" : `${groups ? "Grouping" : distances ? "Measuring" : "Counting"}: ${job.done} of ${many(job.total, "slide")}`} <button type="button" onclick={() => d.stopCounting(job).catch((e) => (failed = e.message))}>Stop</button></p>{/if}
    {@render wrong()}
    {#if failed && may && /no case/i.test(failed) && uncasedSlides.length}
      <div class="case-fix">
        <p class="muted small">Give {uncasedSlides.length === 1 ? "this slide" : "these slides"} a case here, then try again:</p>
        <ul class="left-list">
          {#each uncasedSlides.slice(0, 8) as s (s.id)}
            <li>
              <span>{s.name}</span>
              <button type="button" class="case-btn" aria-label="Set case for {s.name}" disabled={org.busy || !!job} onclick={() => (settingCase = [s])}>Set case…</button>
            </li>
          {/each}
          {#if uncasedSlides.length > 8}<li>and {uncasedSlides.length - 8} more (set cases on the Images tab)</li>{/if}
        </ul>
        {#if uncasedSlides.length > 1 && uncasedSlides.length <= 8}
          <p class="case-all"><button type="button" class="case-btn" disabled={org.busy || !!job} onclick={() => (settingCase = uncasedSlides)}>Set one case for all {uncasedSlides.length}…</button></p>
        {/if}
      </div>
    {:else if cased && !failed}
      <p class="muted small" role="status">Case saved. Choose {groups ? "Group" : distances ? "Measure" : "Count"} to run again.</p>
    {/if}
  </Dialog>
{:else if step === "counted"}
  <Dialog bind:this={box} title={counted.name} wide action={cased ? (groups ? "Group again" : distances ? "Measure again" : "Count again") : null} cancel="Close" ready={!job} onsubmit={count} {onclose}>
    <p>{groups ? "Grouped the cells of" : distances ? "Measured" : "Counted the cells of"} <strong>{many(counted.slides, "slide")}</strong>. {distances || groups ? "The numbers are with the project's patients: choose them" : "Choose the numbers to show"} next to <em>Measured</em>, above the charts. No one has checked these cells.</p>
    {#if counted.compared}{@const c = counted.compared}
      <div class="wide-table"><table>
        <caption>The share of each slide's cells in each group</caption>
        <thead><tr><th scope="col">Mostly around the cells</th>{#each c.slides as s (s.slide)}<th scope="col" title={s.patient}>{s.name}</th>{/each}</tr></thead>
        <tbody>{#each c.groups as [name, color], g (g)}
          <tr><th scope="row"><i class="dot" style:background="rgb({color})"></i> {g + 1}&ensp;{name}</th>{#each c.slides as s (s.slide)}<td>{s.percent[g].toFixed(1)}%</td>{/each}</tr>
        {/each}</tbody>
      </table></div>
      {#if c.caution}<p class="warn">{c.caution}</p>{/if}
      {#if counted.slides > c.slides.length}<p class="muted small">These are the first {c.slides.length} slides.</p>{/if}
      {#if show}<p><button type="button" class="show" onclick={async () => (await show(counted.groups)) && box.close()}>Show these groups on this slide</button></p>{/if}
    {/if}
    {#each [[counted.left_out, counted.left_out_count, "left out"], [counted.no_density, counted.no_density_count, "without a number per mm²"]] as [list, n, what] (what)}
      {#if n}
        <details open={what === "left out" && counted.slides === 0}><summary>{many(n, "slide")} {what}</summary>
          <ul class="left-list">{#each list as l (l.slide)}
            {@const slide = what === "left out" && may && noCase(l) ? slideFor(l) : null}
            <li>
              <span>{l.name}: {l.why}</span>
              {#if slide}
                {#if slide.case}
                  <span class="cased">Case: {slide.case} <button type="button" class="case-btn" aria-label="Change case for {l.name}" disabled={org.busy || !!job} onclick={() => (settingCase = [slide])}>Change…</button></span>
                {:else}
                  <button type="button" class="case-btn" aria-label="Set case for {l.name}" disabled={org.busy || !!job} onclick={() => (settingCase = [slide])}>Set case…</button>
                {/if}
              {/if}
            </li>
          {/each}{#if n > list.length}<li>and {n - list.length} more</li>{/if}</ul>
          {#if what === "left out" && may && uncasedLeft.length > 1}
            <p class="case-all"><button type="button" class="case-btn" disabled={org.busy || !!job} onclick={() => (settingCase = uncasedLeft)}>Set one case for all {uncasedLeft.length}…</button></p>
          {/if}
        </details>
      {/if}
    {/each}
    {#if job}<p role="status">{job.state === "queued" ? "Waiting for another job on the server to end…" : `${groups ? "Grouping" : distances ? "Measuring" : "Counting"}: ${job.done} of ${many(job.total, "slide")}`} <button type="button" onclick={() => d.stopCounting(job).catch((e) => (failed = e.message))}>Stop</button></p>{/if}
    {@render wrong()}
  </Dialog>
{:else}
  <Dialog title="Patient data in this project" wide cancel="Close" {onclose}>
    {#each pts.tables ?? [] as t (t.id)}
      <div class="offer row">
        <span class="grow"><strong>{t.name}</strong>{@render origin(t.origin)}<small>{many(t.rows, "row")}, {many(t.headers.length, "column")}, {t.columns.length} compared with other studies</small></span>
        {#if may}<button type="button" aria-label="Remove {t.name}" disabled={org.busy} onclick={() => went(d.removeTable(t))}>Remove</button>{/if}
      </div>
    {:else}<p class="muted">No tables yet.</p>{/each}
    {#if may}
      <p class="add"><button type="button" onclick={look}>Add published data…</button><button type="button" onclick={() => ([step, failed] = ["file", null])}>Import a file…</button><button type="button" onclick={() => ([step, failed] = ["cells", null])}>Count cells on slides…</button></p>
    {/if}
    {@render wrong()}
  </Dialog>
{/if}
{#if settingCase}<Organise ask={{ what: "case", slides: settingCase }} onclose={() => (settingCase = null)} ondone={() => { cased = true; if (step === "cells" && !uncasedSlides.length && /no case/i.test(failed ?? "")) failed = null; }} />{/if}

<style>
  .offer { border: 1px solid var(--line); border-radius: 10px; padding: 12px; margin-bottom: 10px; } .row { display: flex; align-items: center; gap: 12px; }
  .offer ul { margin: 0 0 8px; padding-left: 20px; font-size: 14px; } .grow { overflow-wrap: anywhere; } details { margin-bottom: 8px; } summary { cursor: pointer; } details ul { padding-left: 20px; font-size: 14px; overflow-wrap: anywhere; }
  .case-fix { margin-top: 8px; } .case-fix ul { padding-left: 20px; font-size: 14px; margin: 4px 0; }
  .left-list li { margin: 4px 0; } .case-btn { margin-left: 6px; padding: 3px 10px; border: 1px solid var(--line); border-radius: 6px; font-size: 13px; } .cased { margin-left: 6px; color: var(--muted); white-space: nowrap; } .case-all { margin: 8px 0 4px 20px; }
  .pick { display: flex; flex-direction: row; align-items: flex-start; gap: 10px; color: var(--text); font-size: 15px; min-height: 32px; margin: 0 0 6px; } .pick input { width: 20px; height: 20px; margin: 2px 0 0; flex: none; accent-color: var(--accent); } .pick span { overflow-wrap: anywhere; min-width: 0; }
  small { display: block; color: var(--muted); font-size: 13px; } h3 { font-size: 15px; margin: 16px 0 4px; }
  .match { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 10px; margin-top: 10px; } .match label { margin: 0; flex: 1; min-width: 140px; } .match select { width: 100%; }
.wide-table { overflow-x: auto; margin: 10px 0; } table { border-collapse: collapse; font-size: 14px; font-variant-numeric: tabular-nums; } caption { text-align: left; color: var(--muted); font-size: 13px; padding-bottom: 4px; } th, td { padding: 5px 14px 5px 0; border-top: 1px solid var(--line); } thead th { border: 0; } th { text-align: left; font-weight: 500; } td, th + th { text-align: right; white-space: nowrap; } .dot { display: inline-block; width: 10px; height: 10px; border-radius: 50%; }
  .under { margin: 0 0 12px 30px; } .show { padding: 6px 14px; border: 1px solid var(--line); border-radius: 6px; }
  .warn { border-left: 3px solid #d28e05; padding-left: 10px; } .add { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 14px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { button { min-height: 44px; } summary { padding: 12px 0; } .pick { min-height: 44px; } .case-btn { margin: 6px 0 0; display: inline-flex; align-items: center; } }
</style>
