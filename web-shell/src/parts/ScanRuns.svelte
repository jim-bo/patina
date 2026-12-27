<script>
  // Outlining and measuring every CT of a project, with a person's check in
  // between: setting it up, how far it is, and what to do next.
  import { api } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";
  import { TEMPLATE, readRuns, runsAt, scansOf, toCheck } from "../lib/scanruns.svelte.js";
  import { me } from "../lib/sharing.svelte.js";
  import Dialog from "./Dialog.svelte";
  let { project, may } = $props();

  let runs = $state(null);
  let error = $state(null);
  let making = $state(false);
  let removing = $state(null);
  let busy = $state(false);
  let gone = false;
  $effect(() => {
    void read();
    return () => (gone = true);
  });
  let timer;
  async function read() {
    clearTimeout(timer);
    try {
      const now = await readRuns(project);
      if (gone) return;
      runs = now;
      // While jobs run, again and again.
      if (now.some((r) => r.jobs.length)) timer = setTimeout(read, 3000);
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
  const go = (r) => work(() => api(`${at(r)}/run`, { method: "POST", body: {} }));
  const stop = (r) => work(() => Promise.all(r.jobs.map((j) => api(`/jobs/${j.id}/cancel`, { method: "POST" }))));
  const remove = (r) => work(() => api(at(r), { method: "DELETE" }));

  let name = $state("Organ volumes and features");
  let structures = $state("Liver, Spleen");
  let network = $state("fine");
  let who = $state("");
  const make = () => {
    const reviewers = who.split(",").map((s) => s.trim()).filter(Boolean);
    return work(() => api(runsAt(project), { method: "POST", body: { name, template: TEMPLATE, reviewers, settings: { structures, network } } }));
  };

  const how = (n, what) => `${n.toLocaleString()} ${what}${n === 1 || what.endsWith("CT series") ? "" : "s"}`;
  function sum(run) {
    const scans = scansOf(run);
    const n = (step, ...states) => scans.filter((s) => states.includes(s.states[step])).length;
    const due = { outline: n("outline", "ready", "stale"), measure: n("measure", "ready", "stale") };
    return {
      scans,
      due,
      check: scans.filter(toCheck),
      facts: [how(scans.length, "CT series"), `${n("outline", "done")} outlined`, `${scans.filter(toCheck).length} to check`, `${n("measure", "done")} measured`, n("measure", "skipped") && `${n("measure", "skipped")} left out`].filter(Boolean).join(" · "),
      next: [due.outline && `Outline ${how(due.outline, "scan")}`, due.measure && `${due.outline ? "measure" : "Measure"} ${how(due.measure, "scan")}`].filter(Boolean).join(", "),
    };
  }
  const SAYS = { outline: { ready: "To outline", running: "Outlining…" }, check: { ready: "To check", stale: "To check again" }, measure: { ready: "Accepted, to measure", stale: "To measure again", running: "Measuring…", done: "Measured", skipped: "Left out" } };
  /// Where a scan is: the first step that is not over.
  function where({ states: s }) {
    if (s.outline !== "done") return SAYS.outline[s.outline] ?? "To outline";
    return SAYS.check[s.check] ?? SAYS.measure[s.measure] ?? "Waiting";
  }
</script>

{#if runs?.length || (runs && may)}
  <section class="runs" aria-labelledby="runs-h">
    <header>
      <div class="grow">
        <h2 id="runs-h">Outline and measure every CT</h2>
        {#if !runs.length}<p class="muted small">A model outlines organs on every CT series here. You accept the outlines or leave a scan out, and the accepted ones are measured into the patient data.</p>{/if}
      </div>
      {#if may}<button onclick={() => ((who = me() ?? ""), (making = true))}>Set up…</button>{/if}
    </header>
    {#if error && !making}<p class="error" role="alert">{error}</p>{/if}
    {#each runs as r (r.id)}
      {@const s = sum(r)}
      <article aria-label={r.name}>
        <div class="line">
          <div class="grow"><strong>{r.name}</strong><p class="muted small" role="status">{s.facts}</p></div>
          {#if s.check.length}<a class={["button", { primary: !s.next }]} href={href.unit(project, s.check[0].id)}>Check {how(s.check.length, "scan")}</a>{/if}
          {#if may && s.next}<button class="primary" disabled={busy} onclick={() => go(r)}>{s.next}</button>{/if}
          {#if may && r.jobs.length}<button disabled={busy} onclick={() => stop(r)}>Stop</button>{/if}
          {#if may}<button class="ghost" onclick={() => (removing = r)}>Remove…</button>{/if}
        </div>
        {#if r.jobs.length}<p class="muted small">{r.jobs.find((j) => j.state === "running")?.message || "Waiting for another job on the server to end"}. {how(r.jobs.length, "job")} left. This goes on when you close the page.</p>{/if}
        {#each r.problems as p (p.slide + p.step)}<p class="error small">{p.name}: {p.why}</p>{/each}
        {#if s.scans.length}
          <details>
            <summary>Scans</summary>
            <ul>{#each s.scans as x (x.id)}<li><a href={href.unit(project, x.id)}><span class="grow">{x.patient} · {x.name}</span><span class="muted">{where(x)}</span></a></li>{/each}</ul>
          </details>
        {/if}
      </article>
    {/each}
  </section>
{/if}

{#if making}
  <Dialog title="Outline and measure every CT" action="Set up" ready={!!name.trim() && !!structures.trim()} onsubmit={make} onclose={() => (making = false)}>
    <label>Name<input bind:value={name} /></label>
    <label>Structures to measure<input bind:value={structures} aria-describedby="runs-names" /></label>
    <p class="muted small" id="runs-names">With commas between, by the names Outline anatomy gives: Liver, Spleen, Left kidney, Right kidney, Aorta.</p>
    <label>Network<select bind:value={network}><option value="fine">Fine: voxels of 1.5 mm</option><option value="coarse">Coarse: voxels of 3 mm, much faster, small structures rough</option></select></label>
    <label>Who checks the outlines<input bind:value={who} placeholder="Login names, with commas between" /></label>
    <p class="muted small">Every CT series with at least 10 slices is included. Nothing starts until you press Outline.</p>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </Dialog>
{/if}
{#if removing}
  <Dialog title="Remove {removing.name}?" action="Remove" onsubmit={() => remove(removing)} onclose={() => (removing = null)}>
    <p>The record of who accepted which scan is deleted, and this can't be undone. The outlines and the numbers measured so far stay.</p>
  </Dialog>
{/if}

<style>
  .runs { background: var(--panel); border: 1px solid var(--line); border-radius: 12px; padding: 14px; margin: 0 0 16px; display: grid; gap: 12px; }
  header, .line { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .grow { flex: 1 1 240px; min-width: 0; overflow-wrap: anywhere; }
  h2 { margin: 0; font-size: 16px; }
  p { margin: 2px 0 0; }
  article { border-top: 1px solid var(--line); padding-top: 12px; }
  details { margin-top: 8px; }
  summary { cursor: pointer; min-height: 32px; display: list-item; align-content: center; }
  ul { list-style: none; margin: 0; padding: 0; max-height: 320px; overflow: auto; }
  li a { display: flex; flex-wrap: wrap; gap: 2px 12px; padding: 8px 4px; border-top: 1px solid var(--line); text-decoration: none; }
  @media (max-width: 720px) { .runs :is(button, .button, summary, li a) { min-height: 44px; } }
</style>
