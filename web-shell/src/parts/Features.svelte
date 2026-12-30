<script>
  // Measure features: the size, shape, attenuation and texture of a structure
  // outlined on the CT series on screen, as a job on the server. The numbers
  // go into the project's patient data; the main ones are shown here.
  import { route, href } from "../lib/router.svelte.js";
  import { api } from "../lib/api.js";
  import { ui, say, tell } from "../lib/shell.svelte.js";
  let { state: at, reload } = $props();

  /// The numbers shown for each structure: the rest is in the table.
  const MAIN = [["shape_volume", "Volume"], ["shape_maximum_diameter", "Longest diameter"], ["intensity_mean", "Mean attenuation"], ["intensity_std", "Standard deviation"]];
  let chosen = $state("");
  let settings = $state("ct");
  let busy = $state(false);
  let gone = false;
  const base = $derived(`/projects/${encodeURIComponent(route.project)}/features`);
  // Which file and which structure, as one value of the list.
  const pick = $derived(chosen || `0 ${at.outlines[0]?.structures[0] ?? ""}`);

  const pause = (ms) => new Promise((go) => setTimeout(go, ms));
  $effect(() => () => (gone = true));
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
        await pause(700);
        if (gone || at.series !== series) return;
        job = await api(`/jobs/${job.id}`);
      }
      at.job = null;
      if (job.state === "failed") say(new Error(`It could not be measured: ${job.error}`), image);
      if (job.state !== "done") return;
      await reload();
      tell("Measured. The numbers are in the project's patient data.");
    } catch (e) {
      at.job = null;
      say(e, image);
    }
  }
  async function start() {
    const image = ui.image;
    const cut = pick.indexOf(" ");
    const file = at.outlines[Number(pick.slice(0, cut))];
    busy = true;
    try {
      const body = { study: at.study, series: at.series, outlines: file.outlines, structures: [pick.slice(cut + 1)], settings };
      at.job = (await api(base, { method: "POST", body })).jobs[0];
    } catch (e) {
      say(e, image);
    }
    busy = false;
  }
  const stop = () => api(`/jobs/${at.job.id}/cancel`, { method: "POST" }).then((j) => (at.job = j)).catch(say);
  const words = ({ name, value, unit }) => {
    if (value == null) return "not defined";
    if (name === "shape_volume") return `${(value / 1000).toFixed(1)} mL`;
    return `${value.toFixed(name.startsWith("shape") ? 1 : 0)} ${unit}`;
  };
  const main = (m) => MAIN.map(([name, label]) => [label, m.features.find((f) => f.name === name)]).filter((x) => x[1]);
  /// Every number measured on this scan, one line each.
  function save() {
    const cell = (v) => (/[",\n]/.test(v) ? `"${v.replaceAll('"', '""')}"` : v);
    const rows = at.measured.flatMap((m) => m.features.map((f) => [at.series, m.name, m.about["Outlined by"], m.about["Outline checked by a person"], f.name, f.value ?? "", f.unit ?? ""]));
    const text = [["series_instance_uid", "table", "outlined_by", "outline_checked", "feature", "value", "unit"], ...rows].map((r) => r.map((v) => cell(String(v))).join(",")).join("\n") + "\n";
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([text], { type: "text/csv" }));
    a.download = "features.csv";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
</script>

<div class="form">
  {#each at.measured as m (m.table)}
    <div>
      <p class="facts"><b>{m.name}</b><br />Outlined by: {m.about["Outlined by"]}. Outline checked by a person: {m.about["Outline checked by a person"]}.</p>
      <dl class="numbers">{#each main(m) as [label, f] (label)}<dt>{label}</dt><dd>{words(f)}</dd>{/each}</dl>
      {#if Number(m.about["Slices the outline leaves out"])}<p class="facts">The outline leaves out {m.about["Slices the outline leaves out"]} slices in between, so the volume may be too small.</p>{/if}
    </div>
  {/each}
  {#if at.measured.length}
    <div class="line wrap"><button class="quiet" onclick={save}>Save all features</button><a class="quiet" href={href.tab(route.project, "patients")}>Patient data</a></div>
  {:else}
    <p class="facts">Size, shape, attenuation and texture of an outlined structure, for research. The numbers go into the project's patient data.</p>
  {/if}
  {#if at.job}
    <p class="facts" role="status">{at.job.state === "cancelling" ? "Stopping…" : at.job.state === "queued" ? "Waiting for another job on the server to end" : `${at.job.message || "Measuring"}…`} <button class="quiet" disabled={at.job.state === "cancelling"} onclick={stop}>Stop</button></p>
  {:else if at.allowed}
    <label>Structure
      <select value={pick} onchange={(e) => (chosen = e.target.value)}>
        {#each at.outlines as o, i (o.outlines)}<optgroup label={o.title || "Outlines"}>{#each o.structures as s, k (k)}<option value={`${i} ${s}`}>{s}</option>{/each}</optgroup>{/each}
      </select>
    </label>
    <label>Settings
      <select bind:value={settings}><option value="ct">Any structure on CT</option><option value="lung-ct">Lung tumour, with filters: slower</option></select>
    </label>
    <div class="line wrap"><button class="solid" disabled={busy} onclick={start}>Measure</button></div>
  {/if}
</div>

<style>
  .numbers { display: grid; grid-template-columns: 1fr auto; gap: 2px 12px; margin: 4px 0; font-size: 13px; }
  .numbers dd { margin: 0; font-variant-numeric: tabular-nums; }
</style>
