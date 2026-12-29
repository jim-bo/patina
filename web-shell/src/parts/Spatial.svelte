<script module>
  /// What was measured last on any slide, to ask the same of the next.
  let before = null;
</script>

<script>
  // How near the cells of two classes lie, which classes are neighbours, and
  // cells per mm² in bands along an outline's border: the same commands and
  // the same result, kept with the cells, as in the Mac app.
  import { run, viewer } from "../lib/viewer.svelte.js";
  import { ui, act, keys, say } from "../lib/shell.svelte.js";
  import { projects } from "../lib/projects.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { publicSite, viewOnly } from "../lib/session.svelte.js";
  import { loadOrganised, mayOrganise } from "../lib/organise.svelte.js";
  import { loadTables } from "../lib/patients.svelte.js";
  import Curves from "./Curves.svelte";
  import PatientData from "./PatientData.svelte";

  const MOST = 8;
  const may = $derived(!viewOnly() && !publicSite());
  const project = $derived(projects.list?.find((p) => p.id === route.project));
  const several = $derived(may && project && mayOrganise(project) && ui.slides.length > 1);
  const classes = $derived(Object.entries(ui.summary?.classes ?? {}).sort((a, b) => b[1] - a[1]).map(([c]) => c || "Unclassified"));
  const outlined = $derived([...new Set(ui.features.filter((f) => f.geometry?.type?.includes("Polygon")).map((f) => f.properties?.classification?.name).filter(Boolean))].sort());

  let ask = $state({ from: "", to: "", radius_um: 30, within: "", border: "", band_um: 50, curve_um: 100, ...before });
  let r = $state(null), busy = $state(false), every = $state(null);
  $effect(() => {
    const [c, o] = [classes, outlined];
    // An empty list may not have been read yet.
    for (const [k, all] of [["from", c], ["to", c], ["within", o], ["border", o]]) if (all.length && ask[k] && !all.includes(ask[k])) ask[k] = "";
  });
  $effect(() => {
    keys.cells;
    ui.features;
    let gone = false;
    run("spatial.get").then((got) => {
      if (gone) return;
      r = got.settings ? got : null;
      // What was measured last, to change one thing about it.
      if (r && !ask.from && !ask.to) for (const k in ask) ask[k] = got.settings[k];
    }).catch(() => gone || (r = null));
    return () => (gone = true);
  });
  const ready = $derived(ask.from && ask.to && ask.radius_um >= 1 && (!ask.border || ask.band_um >= 1) && (ask.curve_um === 0 || (ask.curve_um >= 10 && ask.curve_um <= 500)));
  async function measure() {
    busy = true;
    // The work holds the page still for a moment on a slide of many cells:
    // let the button say so first.
    await new Promise((go) => setTimeout(go, 50));
    const got = await act("spatial.measure", $state.snapshot(ask));
    if (got) [r, before] = [got, $state.snapshot(ask)];
    busy = false;
  }
  async function save() {
    try {
      const { csv } = await run("spatial.get", { csv: true });
      const url = URL.createObjectURL(new Blob(["\ufeff", csv], { type: "text/csv" }));
      Object.assign(document.createElement("a"), { href: url, download: `${(ui.slides.find((s) => s.key === String(route.slide))?.name ?? "slide").replace(/[^\p{L}\p{N} ._-]+/gu, "-")} distances.csv` }).click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (e) {
      say(e);
    }
  }
  async function everySlide() {
    try {
      // So that Undo on the project's page can take it back.
      await Promise.all([loadOrganised(project.id), loadTables(project.id)]);
      every = $state.snapshot(r.settings);
    } catch (e) {
      say(e);
    }
  }
  const coloured = $derived(!!r && viewer.page?.slide?.color_by?.column === r.columns[0]);
  const commonOf = (r) => (Object.entries(r.classes).sort((a, b) => b[1] - a[1]).map(([c]) => c));
  const beside = (r, a, b) => r.contacts.find((c) => (c.a === a && c.b === b) || (c.a === b && c.b === a));
  const times = (x) => (x == null ? "–" : x >= 10 ? `${x.toFixed(0)}×` : x < 0.05 ? "<0.1×" : `${x.toFixed(1)}×`);
  // Blue where a pair is rarer than chance, red where it is more common.
  function tint(x) {
    if (x == null) return "transparent";
    const far = Math.max(-1, Math.min(1, Math.log2(Math.max(x, 1e-3)) / 3));
    return `rgb(${far < 0 ? "60 120 220" : "210 80 60"} / ${Math.abs(far) * 0.7})`;
  }
  const bandedOf = (r) => (r.settings.from ? [...new Set([r.settings.from, r.settings.to])] : commonOf(r).slice(0, 3));
  const n = (x) => x.toLocaleString("en");
</script>

{#if may || r}
  <details class="fold-sec spatial" open={!!r}>
    <summary>Distances between cells</summary>
    {#if may}
      {#if classes.length < 2}<p class="facts">The cells need classes first: use a detector that names them, or set gates and phenotypes on a multiplex slide.</p>{/if}
      <div class="form">
        <div class="axes">
          <label>From each <select bind:value={ask.from}><option value="">Choose…</option>{#each classes as c (c)}<option>{c}</option>{/each}</select></label>
          <label>To the nearest <select bind:value={ask.to}><option value="">Choose…</option>{#each classes as c (c)}<option>{c}</option>{/each}</select></label>
        </div>
        <label>Neighbours are within, in µm <input type="number" min="1" max="500" step="any" bind:value={ask.radius_um} /></label>
        <label>Curves up to, in µm (10 to 500, or 0 for none) <input type="number" min="0" max="500" step="any" bind:value={ask.curve_um} /></label>
        <label>Which cells <select bind:value={ask.within}><option value="">All cells</option>{#each outlined as c (c)}<option value={c}>In outlines of {c}</option>{/each}</select></label>
        <label>Bands along the border of <select bind:value={ask.border}><option value="">No bands</option>{#each outlined as c (c)}<option>{c}</option>{/each}</select></label>
        {#if ask.border}<label>Each band is, in µm <input type="number" min="1" max="2000" step="any" bind:value={ask.band_um} /></label>{/if}
        <button class="solid" disabled={!ready || busy} title={ready ? undefined : ask.from && ask.to ? "A distance above is missing, too small or too large. Curves go up to 10 to 500 µm, or 0 for none." : "Choose two classes of cells first. They may be the same."} onclick={measure}>{busy ? "Measuring…" : "Measure distances"}</button>
      </div>
    {/if}
    {#if r}
      {@const common = commonOf(r)}{@const banded = bandedOf(r)}
      {@const s = r.settings}
      <div class="result">
        {#if !r.current}<p class="stale" role="status">The cells or outlines have changed since this was measured.{may ? " Measure again." : ""}</p>{/if}
        {#if r.pair}
          {@const [q1, q2, q3] = r.pair.quartiles}
          <h4>{s.from} to the nearest {s.to}</h4>
          <p>Median <strong>{q2.toFixed(1)} µm</strong>; half of them between {q1.toFixed(1)} and {q3.toFixed(1)} µm</p>
          <p>{r.pair.percent_within.toFixed(0)}% have one within {s.radius_um} µm; {r.pair.mean_count.toFixed(1)} each on average</p>
          <p class="facts">Cells: {n(r.pair.from_cells)} {s.from}, {n(r.pair.to_cells)} {s.to}{s.within ? `, inside outlines of ${s.within}` : ""}</p>
        {/if}
        {#if r.curves}<Curves curves={r.curves} />{/if}
        {#if common.length > 1}
          <h4>Neighbours, against chance</h4>
          <div class="table-wrap"><table class="near" aria-label="Neighbours, against chance">
            <thead><tr><td></td>{#each common.slice(0, MOST) as c (c)}<th scope="col">{c}</th>{/each}</tr></thead>
            <tbody>{#each common.slice(0, MOST) as a (a)}
              <tr><th scope="row">{a}</th>{#each common.slice(0, MOST) as b (b)}{@const c = beside(r, a, b)}
                <td style:background={tint(c?.ratio)} title={c ? `${a} beside ${b}: ${n(c.pairs)} pairs, ${n(Math.round(c.expected))} by chance` : undefined}>{times(c?.ratio)}</td>{/each}</tr>
            {/each}</tbody>
          </table></div>
          <p class="facts">Pairs within {s.radius_um} µm. 1× is chance: the same cells with their classes dealt out at random.{common.length > MOST ? ` These are the ${MOST} most common classes; the CSV has them all.` : ""}</p>
        {/if}
        {#if r.bands.length}
          <h4>Along the border of {s.border}</h4>
          <div class="table-wrap"><table class="near" aria-label="Along the border of {s.border}">
            <thead><tr><td class="facts">{r.bands.every((b) => b.area_mm2 != null) ? "Cells per mm²" : "Cells per mm², or a count"}</td>{#each banded as c (c)}<th scope="col">{c}</th>{/each}<td class="facts">Area</td></tr></thead>
            <tbody>{#each r.bands as b (b.name)}
              <tr><th scope="row">{b.name}</th>{#each banded as c (c)}{@const v = b.density_per_mm2[c]}{@const k = b.classes[c] ?? 0}
                <td title={b.area_mm2 == null ? `${n(k)} cells; the area is not known` : `${n(k)} cells in ${b.area_mm2.toFixed(3)} mm²`}>{v == null ? `${n(k)} cells` : n(Math.round(v))}</td>{/each}<td class="facts">{b.area_mm2 == null ? "not known" : `${b.area_mm2.toFixed(2)} mm²`}</td></tr>
            {/each}</tbody>
          </table></div>
          {#if r.inside_text}<p>{r.inside_text}</p>{/if}
        {/if}
        {#each r.notes as t (t)}<p class="facts">{t}</p>{/each}
        <p class="facts">{r.checked === "no" ? "No one has checked these cells or their classes." : "Whether a person checked these cells and their classes is not stated."}</p>
        <div class="acts">
          <button class="quiet" onclick={save}>Save as CSV</button>
          {#if r.columns[0]}<button class="quiet" title={r.columns[0]} onclick={() => act("detections.color-by", { by: coloured ? "class" : r.columns[0] })}>{coloured ? "Colour cells by class" : "Colour cells by distance"}</button>{/if}
          {#if several}<button class="quiet" title="The other slides of the project, with the same settings, into the patient data" onclick={everySlide}>Measure every slide like this…</button>{/if}
          {#if may}<button class="quiet" title="The cells stay" onclick={() => act("spatial.remove")}>Remove result</button>{/if}
        </div>
      </div>
    {/if}
  </details>
{/if}
{#if every}<PatientData start="cells" may distances={every} onclose={() => (every = null)} />{/if}

<style>
  .result { margin-top: 14px; font-size: 14px; } .result p { margin: 2px 0; } h4 { margin: 14px 0 4px; font-size: 14px; }
  .stale { color: #f5a524; } .acts { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 10px; } .acts button { border: 1px solid var(--line); }
  .near { border-collapse: separate; border-spacing: 2px; font-size: 13px; font-variant-numeric: tabular-nums; } .near th { text-align: left; font-weight: 500; padding: 4px 6px; white-space: nowrap; } .near thead th { white-space: normal; vertical-align: bottom; } .near td { padding: 4px 8px; border-radius: 4px; white-space: nowrap; }
</style>
