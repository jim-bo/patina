<script>
  // Quality checks of a project's multiplex slides, and a lab's own check of
  // them: setting either up, how far it is, what the check found, and signing
  // the version that the lab will use.
  import { api } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import { runsAt, scansOf } from "../lib/scanruns.svelte.js";
  import { CHECK, FAULTS, USE, answersOf, isMultiplex, jobsOf, percent, rate, readQcRuns } from "../lib/multiplexqc.svelte.js";
  import { projects } from "../lib/projects.svelte.js";
  import { me } from "../lib/sharing.svelte.js";
  import Dialog from "./Dialog.svelte";
  let { project, may } = $props();
  const MANUAL = "https://jim-bo.github.io/patina/multiplex-qc.html";

  let runs = $state(null);
  let jobs = $state([]);
  let problems = $state([]);
  let error = $state(null);
  let making = $state(null);
  let signing = $state(null);
  let removing = $state(null);
  let busy = $state(false);
  let gone = false;
  let started = [];
  $effect(() => {
    void read();
    return () => (gone = true);
  });
  let timer;
  async function read() {
    clearTimeout(timer);
    try {
      const [now, open] = await Promise.all([readQcRuns(project), jobsOf(project)]);
      if (gone) return;
      [runs, jobs] = [now, open.filter((j) => j.kind === "slide_qc")];
      if (jobs.length) timer = setTimeout(read, 3000);
      else if (started.length) {
        const over = await Promise.all(started.map((id) => api(`/jobs/${id}`).catch(() => null)));
        started = [];
        problems = over.flatMap((j) => (j?.result?.slides ?? [{ error: j?.error }]).filter((s) => s.error).map((s) => ({ name: ui.slides.find((x) => x.id === s.slide)?.name ?? "A slide", why: s.error })));
      }
    } catch (e) {
      if (!gone) error = e.message;
    }
  }
  const at = (r) => `${runsAt(project)}/${r.id}`;
  async function work(what) {
    busy = true;
    error = null;
    try {
      await what();
      await read();
      return true;
    } catch (e) {
      error = e.message;
      return false;
    } finally {
      busy = false;
    }
  }
  const go = (r) =>
    work(async () => {
      problems = [];
      started = (await api(`${at(r)}/run`, { method: "POST", body: {} })).jobs.map((j) => j.id ?? j);
    });
  const stop = () => work(() => Promise.all(jobs.map((j) => api(`/jobs/${j.id}/cancel`, { method: "POST" }))));
  const remove = (r) => work(() => api(at(r), { method: "DELETE" }));

  // ---- setting up ----
  const CUT = [["lenient", "Lenient: flags about 2% of ordinary tissue"], ["standard", "Standard: flags about 5% of ordinary tissue"], ["strict", "Strict: flags about 10% of ordinary tissue"]];
  // Neither the nuclear stain nor autofluorescence is a marker to pick.
  const DENSE = /dapi|hoechst|\bdna|autofluor|\baf\d*\b/i;
  let form = $state({});
  let signed = $state([]);
  const channels = $derived([...new Set(ui.slides.filter(isMultiplex).flatMap((s) => s.channel_names))]);
  async function open(kind) {
    error = null;
    form = {
      name: kind === CHECK ? "Check of the multiplex QC" : "Multiplex slide QC",
      use: "", who: me() ?? "", strictness: "standard", faults: FAULTS.map(([k]) => k), markers: [], nuclear: "", autofluorescence: "",
      areas: 20, slides: 10, caught: 80, alarms: 10, flagged: 20, usable: 80, from: "",
    };
    making = kind;
    if (kind !== USE) return;
    // The versions that were signed, wherever that was.
    const all = await Promise.allSettled([project, ...projects.list.map((p) => p.id).filter((p) => p !== project).slice(0, 40)].map((p) => api(`${runsAt(p)}?brief=true`)));
    signed = all.flatMap((r) => r.value ?? []).filter((w) => w.template === CHECK && w.lock).map((w) => w.lock).sort((a, b) => b.at.localeCompare(a.at));
    if (making === USE && signed.length) form.from = signed[0].workflow;
  }
  const flip = (k, v) => (form[k] = form[k].includes(v) ? form[k].filter((x) => x !== v) : [...form[k], v]);
  const make = () => {
    const from = signed.find((l) => l.workflow === form.from);
    const own = {
      faults: form.faults.length === FAULTS.length ? [] : form.faults,
      strictness: form.strictness, markers: form.markers, nuclear: form.nuclear, autofluorescence: form.autofluorescence,
    };
    const body = {
      name: form.name, template: making, protocol: form.use,
      reviewers: form.who.split(",").map((s) => s.trim()).filter(Boolean),
      settings:
        making === CHECK
          ? { ...own, areas_per_slide: +form.areas, min_slides: +form.slides, min_caught: form.caught / 100, max_false_alarms: form.alarms / 100 }
          : { ...(from ? {} : own), max_flagged: form.flagged / 100, min_usable: form.usable / 100 },
      ...(making === USE && from && { checked_by: { project: from.project, workflow: from.workflow } }),
    };
    return work(() => api(runsAt(project), { method: "POST", body }));
  };

  // ---- signing ----
  let scope = $state("");
  const sign = () => work(() => api(`${at(signing)}/lock`, { method: "POST", body: { scope } }));

  /// Every judged area with its place, the answer and what Patina had flagged.
  async function save(r) {
    try {
      const text = await answersOf(project, r);
      const a = Object.assign(document.createElement("a"), { href: URL.createObjectURL(new Blob([text], { type: "text/csv" })), download: `${r.name}.csv` });
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) {
      error = e.message;
    }
  }

  const how = (n, what) => `${n.toLocaleString()} ${what}${n === 1 ? "" : "s"}`;
  const WAITS = ["ready", "stale", "sent_back"];
  function sum(run) {
    const slides = scansOf(run);
    const person = run.template === CHECK ? "judge" : "review";
    const due = slides.filter((s) => ["ready", "stale"].includes(s.states.checks));
    const mine = slides.filter((s) => WAITS.includes(s.states[person]));
    const done = slides.filter((s) => s.states[person] === "done").length;
    return { slides, person, due, mine, facts: [how(slides.length, "slide"), `${slides.length - due.length} checked by Patina`, `${done} ${person === "judge" ? "judged" : "decided"}`].join(" · ") };
  }
  const where = (s, person) => (s.states.checks !== "done" ? "Waiting for Patina's checks" : s.states[person] === "sent_back" ? "Outside the limits: look at it" : WAITS.includes(s.states[person]) ? (person === "judge" ? "To judge" : "To decide") : s.states[person] === "done" ? "Done" : "Waiting");
  const day = (d) => new Date(d).toLocaleDateString(undefined, { dateStyle: "medium" });
</script>

{#snippet report(r)}
  {@const q = r.multiplex_qc}
  {@const t = q.tally}
  {@const who = (l) => q.names[l] || l}
  <div class="report">
    <h3>What the check says so far</h3>
    <dl>
      <div><dt>Bad areas that the checks catch</dt><dd>{rate(t.caught)}</dd><small>You asked for at least {percent(q.limits.min_caught)}</small></div>
      <div><dt>Good areas flagged by mistake</dt><dd>{rate(t.false_alarms)}</dd><small>You asked for at most {percent(q.limits.max_false_alarms)}</small></div>
      <div><dt>Flagged areas that people would leave out</dt><dd>{t.flagged_bad} of {t.flagged}</dd><small>The rest were flagged for nothing</small></div>
      <div><dt>Slides judged</dt><dd>{t.slides} of {t.of_slides}</dd><small>You asked for at least {q.limits.min_slides}</small></div>
    </dl>
    {#if t.caught_one_worse != null && t.caught.share}<p class="small why">This rests on {how(t.flagged_bad + t.passed_bad, "area")} that people would leave out. Had they left out one more that Patina let pass, it would have caught {percent(t.caught_one_worse)}, not {percent(t.caught.share)}.</p>{/if}
    <p class="small">People judged {how(t.areas, "area")}{t.cannot_tell ? ` and couldn't tell for ${t.cannot_tell}` : ""}. Of the {t.flagged} that Patina had flagged they would leave out {t.flagged_bad}, wholly or for some markers. Of the {t.passed} that it had let pass they would leave out {t.passed_bad}. The percentages are worked out from these for all the tissue on the slides.{t.caught.low == null && t.slides ? " With fewer than 5 slides there is no range to give." : ""}</p>
    <p class="small">Folds, dim patches, antibody specks and a failed stain are often missed. <a href={MANUAL} target="_blank" rel="noopener">What the checks miss</a></p>
    {#if Object.keys(t.faults).length || Object.keys(t.markers).length}
      <details>
        <summary>By fault and by marker</summary>
        {#if Object.keys(t.faults).length}
          <table>
            <thead><tr><th>Fault</th><th>Flagged for it: people would leave out</th><th>Named by people: flagged for that</th></tr></thead>
            <tbody>{#each Object.entries(t.faults) as [k, [f, fb, n, nf]] (k)}<tr><th>{q.fault_names[k] ?? k}</th><td>{f ? `${fb} of ${f}` : "none flagged"}</td><td>{n ? `${nf} of ${n}` : "not named"}</td></tr>{/each}</tbody>
          </table>
        {/if}
        {#if Object.keys(t.markers).length}
          <table>
            <thead><tr><th>Marker</th><th>People couldn't use it: flagged for that marker</th></tr></thead>
            <tbody>{#each Object.entries(t.markers) as [k, [n, c]] (k)}<tr><th>{k}</th><td>{c} of {n}</td></tr>{/each}</tbody>
          </table>
        {/if}
      </details>
    {/if}
    {#if t.areas}<button class="ghost" onclick={() => save(r)}>Download the answers (CSV)</button>{/if}
    {#if q.lock}
      <p class="ok">Signed by {who(q.lock.by)} on {day(q.lock.at)}, for: {q.lock.scope}. Set up a slide QC from it with “Check slides…”. Other settings need a check of their own.</p>
    {:else if q.unmet.length}
      <p class="small">Before it can be signed:</p>
      <ul class="unmet">{#each q.unmet as u (u)}<li>{u}</li>{/each}</ul>
    {:else if may}
      <button class="primary" onclick={() => ((scope = r.protocol), (signing = r))}>Sign this version…</button>
    {/if}
  </div>
{/snippet}

{#if runs?.length || (runs && may)}
  <section class="runs" aria-labelledby="mxqc-h">
    <header>
      <div class="grow">
        <h2 id="mxqc-h">Quality of the multiplex slides</h2>
        {#if !runs.length}<p class="muted small">Patina flags areas with blur, folds, debris, antibody specks or a weak stain, marker by marker, and a person decides. Its settings are a starting point. Check them on your own slides before you rely on them. <a href={MANUAL} target="_blank" rel="noopener">How it works</a></p>{/if}
      </div>
      {#if may}
        <button onclick={() => open(USE)}>Check slides…</button>
        <button onclick={() => open(CHECK)}>Test the settings on our slides…</button>
      {/if}
    </header>
    {#if error && !making && !signing}<p class="error" role="alert">{error}</p>{/if}
    {#if jobs.length}
      <div class="line"><p class="muted small grow" role="status">{jobs.find((j) => j.state === "running")?.message || "Checking the slides"}. A large slide takes several minutes. This goes on when you close the page.</p>{#if may}<button disabled={busy} onclick={stop}>Stop</button>{/if}</div>
    {/if}
    {#each problems as p (p.name + p.why)}<p class="error small">{p.name}: {p.why}</p>{/each}
    {#each runs as r (r.id)}
      {@const s = sum(r)}
      <article aria-label={r.name}>
        <div class="line">
          <div class="grow">
            <strong>{r.name}</strong>
            <p class="muted small" role="status">{s.facts}</p>
            {#if r.template === USE}<p class={["small", r.multiplex_qc.checked ? "ok" : "why"]}>{r.multiplex_qc.text}.</p>{/if}
          </div>
          {#if s.mine.length && !r.lock?.scope || (r.template === USE && s.mine.length)}<a class={["button", { primary: !s.due.length }]} href={href.check(project, s.mine[0].id)}>{r.template === CHECK ? "Judge" : "Look at"} {how(s.mine.length, "slide")}</a>{/if}
          {#if may && s.due.length && !jobs.length}<button class="primary" disabled={busy} onclick={() => go(r)}>Check {how(s.due.length, "slide")}</button>{/if}
          {#if may}<button class="ghost" onclick={() => (removing = r)}>Remove…</button>{/if}
        </div>
        {#if r.template === CHECK && r.multiplex_qc.tally.slides}{@render report(r)}{/if}
        <details>
          <summary>Settings and slides</summary>
          <ul class="set">{#each r.multiplex_qc.settings as x (x)}<li>{x}</li>{/each}</ul>
          <ul class="slides">{#each s.slides as x (x.id)}<li><a href={href.check(project, x.id)}><span class="grow">{x.name}</span><span class="muted">{where(x, s.person)}</span></a></li>{/each}</ul>
        </details>
      </article>
    {/each}
  </section>
{/if}

{#if making}
  {@const from = making === USE && signed.find((l) => l.workflow === form.from)}
  <Dialog wide title={making === CHECK ? "Test the settings on our slides" : "Check multiplex slides"} action="Set up" ready={!!form.name.trim() && (!!from || form.faults.length > 0) && (making === USE || !!form.use.trim())} onsubmit={make} onclose={() => (making = null)}>
    {#if making === CHECK}<p class="small">Your people judge a sample of areas on every multiplex slide of this project, without being told what Patina flagged. Use slides from your own lab, and make sure that some have faults. Then you see what was caught and missed, and can sign the version. For a clinical test, set these numbers by your lab's own validation rules. <a href={MANUAL} target="_blank" rel="noopener">How it works</a></p>{/if}
    <label>Name<input bind:value={form.name} /></label>
    {#if making === CHECK}<label>What will the slides be used for?<input bind:value={form.use} placeholder="Such as: research counts of T cells in lung" /></label>{/if}
    <label>{making === CHECK ? "Who judges the areas" : "Who decides about the slides"}<input bind:value={form.who} placeholder="Login names, with commas between" /></label>
    {#if making === USE}
      <label>Settings<select bind:value={form.from}>
        {#each signed as l (l.workflow)}<option value={l.workflow}>Checked by your lab: {l.name}, {day(l.at)}, for {l.scope}</option>{/each}
        <option value="">Set here, not checked by your lab</option>
      </select></label>
    {/if}
    {#if !from}
      <fieldset><legend>Faults that matter</legend>{#each FAULTS as [k, n] (k)}<label class="tick"><input type="checkbox" checked={form.faults.includes(k)} onchange={() => flip("faults", k)} />{n}</label>{/each}</fieldset>
      <label>How strict<select bind:value={form.strictness}>{#each CUT as [k, n] (k)}<option value={k}>{n}</option>{/each}</select></label>
      <fieldset><legend>Markers that matter (none ticked: all of them)</legend>{#each channels.filter((m) => !DENSE.test(m)) as m (m)}<label class="tick"><input type="checkbox" checked={form.markers.includes(m)} onchange={() => flip("markers", m)} />{m}</label>{/each}</fieldset>
      <details><summary>Channels that Patina doesn't recognise</summary>
        <label>Nuclear stain<select bind:value={form.nuclear}><option value="">Recognised by its name</option>{#each channels as m (m)}<option>{m}</option>{/each}</select></label>
        <label>Autofluorescence<select bind:value={form.autofluorescence}><option value="">Recognised by its name, if there is one</option>{#each channels as m (m)}<option>{m}</option>{/each}</select></label>
      </details>
    {/if}
    {#if making === CHECK}
      <fieldset class="num"><legend>What it must reach before you can sign it. Decide this now, for that use</legend>
        <label>Bad areas caught, at least %<input type="number" min="0" max="100" bind:value={form.caught} /></label>
        <label>Good areas flagged, at most %<input type="number" min="0" max="100" bind:value={form.alarms} /></label>
        <label>Slides, at least (5 or more)<input type="number" min="5" bind:value={form.slides} /></label>
        <label>Areas to judge on each slide<input type="number" min="2" max="40" bind:value={form.areas} /></label>
      </fieldset>
    {:else}
      <fieldset class="num"><legend>A slide outside these limits is listed first</legend>
        <label>Areas flagged, at most %<input type="number" min="0" max="100" bind:value={form.flagged} /></label>
        <label>Usable for every marker, at least %<input type="number" min="0" max="100" bind:value={form.usable} /></label>
      </fieldset>
    {/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Dialog>
{/if}
{#if signing}
  <Dialog title="Sign this version" action="Sign" ready={!!scope.trim()} onsubmit={sign} onclose={() => (signing = null)}>
    <p>You say that these settings are good enough for the use below. Your name, the settings, the version of the checks and this report are kept together, and none of it can be edited afterwards. Folds, dim patches, antibody specks and a failed stain are often missed, and a fault over the whole slide always is.</p>
    <p>Patina doesn't certify it. For a clinical test your lab's own rules say what else is needed, such as more slides, known faults and a second reader.</p>
    <label>Good enough for<input bind:value={scope} /></label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Dialog>
{/if}
{#if removing}
  <Dialog title="Remove {removing.name}?" action="Remove" onsubmit={() => remove(removing)} onclose={() => (removing = null)}>
    <p>{removing.lock && removing.template === CHECK ? "The report and its signature are deleted here, and this can't be undone. Slide QC that was set up from it keeps a copy." : "The run is deleted, and this can't be undone. The outlines and what was measured stay with the slides."}</p>
  </Dialog>
{/if}

<style>
  .runs { background: var(--panel); border: 1px solid var(--line); border-radius: 12px; padding: 14px; margin: 0 0 16px; display: grid; gap: 12px; }
  header, .line { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .grow { flex: 1 1 240px; min-width: 0; overflow-wrap: anywhere; }
  h2 { margin: 0; font-size: 16px; } h3 { margin: 0; font-size: 14px; }
  p { margin: 2px 0 0; }
  .ok { color: var(--acc, #7fd1b9); } .why { color: #f0d68a; }
  article { border-top: 1px solid var(--line); padding-top: 12px; display: grid; gap: 8px; }
  .report { display: grid; gap: 8px; justify-items: start; border: 1px solid var(--line); border-radius: 10px; padding: 12px; }
  dl { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 10px 18px; margin: 0; width: 100%; }
  dt { font-size: 13px; color: var(--muted, #a9b0b5); } dd { margin: 0; font-size: 17px; font-weight: 600; } dl small { color: var(--muted, #a9b0b5); }
  table { border-collapse: collapse; font-size: 13px; margin: 6px 0; } th, td { text-align: left; padding: 4px 12px 4px 0; vertical-align: top; font-weight: 400; } thead th { color: var(--muted, #a9b0b5); }
  summary { cursor: pointer; min-height: 32px; display: list-item; align-content: center; }
  .slides { list-style: none; margin: 0; padding: 0; max-height: 320px; overflow: auto; }
  .slides a { display: flex; flex-wrap: wrap; gap: 2px 12px; padding: 8px 4px; border-top: 1px solid var(--line); text-decoration: none; }
  .set, .unmet { margin: 0 0 8px; padding-left: 20px; font-size: 13.5px; }
  fieldset { border: 1px solid var(--line); border-radius: 8px; margin: 0 0 12px; padding: 8px 12px; display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 2px 12px; }
  .num { grid-template-columns: repeat(auto-fill, minmax(200px, 1fr)); gap: 0 14px; } legend { font-size: 13px; padding: 0 4px; }
  fieldset .tick.tick { display: flex; flex-direction: row; align-items: center; justify-content: flex-start; gap: 8px; min-height: 32px; margin: 0; } .tick.tick input { width: auto; margin: 0; }
  @media (max-width: 720px) { .runs :is(button, .button, summary, .slides a), .tick { min-height: 44px; } }
</style>
