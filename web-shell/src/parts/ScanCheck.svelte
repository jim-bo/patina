<script>
  // A person's check of the outlines a model drew on the scan on screen, as
  // one step of a workflow: accept them, or leave the scan out and say why.
  // Only the scans accepted here are measured.
  import { api } from "../lib/api.js";
  import { href } from "../lib/router.svelte.js";
  import { loadWork } from "../lib/places.svelte.js";
  import { runsAt } from "../lib/scanruns.svelte.js";
  import { act, say, tell } from "../lib/shell.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  let { check, reload } = $props();

  const { step, given } = $derived(check);
  const item = (id) => step.sheet.items.find((i) => i.id === id);
  let verdict = $state("");
  let reasons = $state([]);
  let note = $state("");
  let busy = $state(false);
  // Outlines drawn again are looked at afresh.
  const stale = $derived(check.scan.states.check === "stale");
  $effect.pre(() => {
    const was = stale ? null : given?.answers;
    [verdict, reasons, note] = [was?.verdict ?? "", was?.reasons ?? [], was?.note ?? ""];
  });
  const words = { accept: "Accept", "leave out": "Leave the scan out" };

  const same = (a, b) => a.toLowerCase() === b.toLowerCase();
  const masks = $derived((viewer.page?.series?.outlines ?? []).filter((m) => m.stored && m.structures));
  const drawn = $derived(masks.flatMap((m) => m.structures.filter((s) => check.wanted.some((w) => same(w, s.name))).map((s) => ({ ...s, source: m.source }))));
  const missing = $derived(masks.length ? check.wanted.filter((w) => !drawn.some((s) => same(s.name, w))) : []);
  function show(s) {
    act("series.structure", { source: s.source, number: s.number, go: true });
  }
  async function save() {
    busy = true;
    const answers = { verdict, note, reasons: verdict === "accept" ? [] : reasons };
    try {
      await api(`${runsAt(check.project)}/${check.run.id}/answer`, { method: "POST", body: { slide: check.unit, step: step.id, answers } });
      tell(verdict === "accept" ? "Accepted. The scan can be measured." : "Left out. The scan is not measured.");
      void loadWork();
      await reload();
    } catch (e) {
      say(e);
    }
    busy = false;
  }
</script>

<div class="form">
  <p class="facts"><b>{check.run.name}</b>{#if stale}<br />The outlines or the settings changed since they were checked.{:else if given}<br />{given.answers.verdict === "accept" ? "Accepted" : "Left out"} by {given.by}.{/if}</p>
  <p class="facts">{step.help}</p>
  <div class="line wrap">{#each drawn as s (s.source + s.number)}<button class="quiet show" onclick={() => show(s)}><i class="dot" style:background={s.color}></i>Show {s.name}</button>{/each}</div>
  {#if missing.length}<p class="facts">Not outlined on this scan: {missing.join(", ")}.</p>{/if}
  <fieldset>
    <legend>{item("verdict").question}</legend>
    {#each item("verdict").options as v (v)}<label class="pick"><input type="radio" value={v} bind:group={verdict} />{words[v] ?? v}</label>{/each}
  </fieldset>
  {#if verdict && verdict !== "accept"}
    <fieldset>
      <legend>{item("reasons").question}</legend>
      {#each item("reasons").options as r (r)}<label class="pick"><input type="checkbox" value={r} bind:group={reasons} />{r[0].toUpperCase() + r.slice(1)}</label>{/each}
    </fieldset>
  {/if}
  <label>Note<input bind:value={note} /></label>
  <div class="line wrap">
    <button class="solid" disabled={busy || !verdict} onclick={save}>Save</button>
    {#if check.next}<a class="quiet" href={href.unit(check.project, check.next.id)}>Next scan to check</a>{:else if given && !stale}<a class="quiet" href={href.project(check.project)}>Back to the project</a>{/if}
  </div>
</div>

<style>
  fieldset { border: 0; padding: 0; margin: 4px 0; display: grid; gap: 4px; }
  legend { padding: 0 0 4px; font-size: 13px; }
  .form fieldset .pick { display: flex; flex-direction: row; align-items: center; gap: 8px; min-height: 28px; }
  .form fieldset .pick input { width: auto; padding: 0; min-height: 0; flex: none; }
  .show { display: flex; align-items: center; gap: 6px; }
  :global(.app.phone) .form fieldset .pick { min-height: 44px; }
</style>
