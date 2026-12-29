<script>
  // Outline anatomy: a model outlines organs, bones, muscles and vessels on
  // the CT series on screen, as a job on the server. The outlines are stored
  // with the scan, so they come up in the list of those stored with it. Here
  // are the start, the progress, and what to do with them afterwards.
  import { route } from "../lib/router.svelte.js";
  import { api } from "../lib/api.js";
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { ui, say, tell } from "../lib/shell.svelte.js";
  let { state: at, reload } = $props();

  let fast = $state(false);
  let dialog = $state(null);
  let busy = $state(false);
  let gone = false;
  const base = $derived(`/projects/${encodeURIComponent(route.project)}/anatomy`);
  const mine = $derived(`${base}/${at.study}/${at.series}`);

  /// The scan again, with the outlines it has now, at the same slice.
  async function refresh() {
    const { slice, window: [width, center] } = viewer.page.series;
    await run("series.open", { project: route.project, study: at.study, series: at.series, slice });
    // Refused while the scan is still being listed.
    for (let i = 0; i < 40; i++) {
      if (viewer.page?.series?.shown) break;
      await pause(250);
    }
    await run("series.window", { width, center }).catch(() => {});
    await reload();
  }
  const pause = (ms) => new Promise((go) => setTimeout(go, ms));
  $effect(() => () => (gone = true));
  // Follow the job, also one that was started elsewhere.
  let followed = null;
  $effect(() => {
    if (at.job && followed !== at.job.id) follow(at.job);
  });
  async function follow(job) {
    const image = ui.image;
    followed = job.id;
    const { series } = at;
    try {
      while (["queued", "running", "cancelling"].includes(job.state)) {
        at.job = job;
        await pause(1000);
        if (gone || at.series !== series) return;
        job = await api(`/jobs/${job.id}`);
      }
      at.job = null;
      if (job.state === "failed") say(new Error(`The anatomy could not be outlined: ${job.error}`), image);
      if (job.state !== "done") return;
      await refresh();
      tell(`${job.result.structures} structures outlined. Nobody has checked them.`);
    } catch (e) {
      at.job = null;
      say(e, image);
    }
  }
  async function start() {
    const image = ui.image;
    busy = true;
    try {
      const r = await api(base, { method: "POST", body: { study: at.study, series: at.series, fast } });
      at.job = r.jobs[0];
    } catch (e) {
      say(e, image);
    }
    busy = false;
  }
  const stop = () => api(`/jobs/${at.job.id}/cancel`, { method: "POST" }).then((j) => (at.job = j)).catch(say);
  async function remove() {
    dialog.close();
    try {
      await api(mine, { method: "DELETE" });
      await refresh();
    } catch (e) {
      say(e);
    }
  }
  /// The volumes as a table, as the Mac app writes it.
  async function save() {
    try {
      const v = await api(mine);
      const rows = v.structures.map((s) => [v.series, s.name, s.group, s.volume_ml?.toFixed(3) ?? "", s.reaches_end_of_scan ? "yes" : "no", v.model, "no"]);
      const text = [["series_instance_uid", "structure", "group", "volume_ml", "reaches_end_of_scan", "model", "checked"], ...rows].map((r) => r.join(",")).join("\n") + "\n";
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([text], { type: "text/csv" }));
      a.download = "anatomy-volumes.csv";
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) {
      say(e);
    }
  }
  const progress = $derived.by(() => {
    const j = at.job;
    if (!j) return "";
    if (j.state === "cancelling") return "Stopping…";
    if (j.state === "queued") return "Waiting for another job on the server to end";
    return j.total ? `Outlining anatomy: ${Math.round(j.fraction * 100)}%` : j.message || "Outlining anatomy…";
  });
</script>

<div class="form">
  {#if at.job}
    <p class="facts" role="status">{progress} <button class="quiet" disabled={at.job.state === "cancelling"} onclick={stop}>Stop</button></p>
    <p class="facts">You can close the page meanwhile.</p>
  {:else}
    {#if at.outlined}
      <p class="facts">Outlined by a model. Nobody has checked the outlines or volumes. They are in the list above.</p>
      <div class="line wrap">
        <button class="quiet" onclick={save}>Save volumes</button>
        {#if at.allowed}<button class="quiet" onclick={() => dialog.showModal()}>Remove…</button>{/if}
      </div>
    {:else}
      <p class="facts">A model outlines up to 117 organs, bones, muscles and vessels, and gives their volumes. Nobody has checked what it draws: not for diagnosis.</p>
    {/if}
    {#if at.allowed}
      <label>Detail
        <select bind:value={fast}><option value={false}>Fine: 1.5 mm, usually some minutes</option><option value={true}>Fast: 3 mm, small structures come out rough</option></select>
      </label>
      <div class="line wrap"><button class={at.outlined ? "quiet" : "solid"} disabled={busy} onclick={start}>{at.outlined ? "Outline again" : "Outline anatomy"}</button></div>
    {/if}
  {/if}
</div>

<dialog class="ask" bind:this={dialog} aria-labelledby="no-anatomy">
  <h2 id="no-anatomy">Remove the outlined anatomy?</h2>
  <p>It goes for everyone in the project. To have it back, outline the scan again.</p>
  <div class="line"><button class="cancel" onclick={() => dialog.close()}>Cancel</button><button class="danger" onclick={remove}>Remove outlines</button></div>
</dialog>
