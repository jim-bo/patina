<script module>
  /// The groups learned lately on each slide, the last first, to find them
  /// again on the next.
  let seen = [];
  const learned = (m) => (seen = [m, ...seen.filter((k) => k.learned_on !== m.learned_on)].slice(0, 5));
  const forget = (slide) => (seen = seen.filter((k) => k.learned_on !== slide));
</script>

<script>
  // Cells in groups by the classes of the cells around them: the same
  // commands and the same result, kept with the cells, as in the Mac app.
  import { run, viewer } from "../lib/viewer.svelte.js";
  import { ui, act, keys, say } from "../lib/shell.svelte.js";
  import { projects } from "../lib/projects.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { publicSite, viewOnly } from "../lib/session.svelte.js";
  import { loadOrganised, mayOrganise } from "../lib/organise.svelte.js";
  import { loadTables, pts, groupsTitle as title } from "../lib/patients.svelte.js";
  import PatientData from "./PatientData.svelte";

  const [MOST, MOST_GROUPS] = [8, 12];
  const may = $derived(!viewOnly() && !publicSite());
  const project = $derived(projects.list?.find((p) => p.id === route.project));
  const several = $derived(may && project && mayOrganise(project) && ui.slides.length > 1);
  const classes = $derived(Object.keys(ui.summary?.classes ?? {}).length);
  const outlined = $derived([...new Set(ui.features.filter((f) => f.geometry?.type?.includes("Polygon")).map((f) => f.properties?.classification?.name).filter(Boolean))].sort());

  let ask = $state({ near: 10, groups: 6, within: "" });
  let r = $state(null), busy = $state(false), every = $state(null);
  let known = $state.raw(seen), like = $state("");
  const slide = $derived(ui.slides.find((s) => s.key === String(route.slide))?.name);
  // Those in the project's tables come first: an older result on a slide can
  // have the same title.
  const shared = $derived(project && pts.project === project.id ? (pts.tables ?? []).map((t) => t.measured?.groups).filter(Boolean) : []);
  const others = $derived([...shared, ...known].filter((m, i, all) => m.learned_on !== slide && all.findIndex((o) => title(o) === title(m)) === i));
  $effect(() => {
    if (several && classes > 1) loadTables(project.id);
  });
  $effect(() => {
    if (outlined.length && ask.within && !outlined.includes(ask.within)) ask.within = "";
    if (like && !others.some((m) => title(m) === like)) like = "";
  });
  let shown = "";
  $effect(() => {
    keys.cells;
    ui.features;
    let gone = false;
    run("spatial.groups").then((got) => {
      if (gone) return;
      r = got.groups ? got : null;
      if (!r) known = forget(slide);
      else if (!r.learned_on) known = learned(r.model);
      // The form starts from the result, so that what it says is what is on
      // the slide until someone changes it.
      const made = r && `${route.slide} ${r.created}`;
      if (r && made !== shown) ask = { near: r.settings.near, groups: r.groups.length, within: r.settings.within };
      shown = made;
    }).catch(() => gone || (r = null));
    return () => (gone = true);
  });
  const ready = $derived(classes > 1 && (like || (ask.near >= 3 && ask.near <= 100 && ask.groups >= 2 && ask.groups <= MOST_GROUPS)));
  async function group() {
    busy = true;
    await new Promise((go) => setTimeout(go, 50));
    const model = others.find((m) => title(m) === like);
    const got = await act("spatial.group", model ? { like: model, within: ask.within } : $state.snapshot(ask));
    if (got) r = got;
    busy = false;
  }
  async function save() {
    try {
      const { csv } = await run("spatial.groups", { csv: true });
      const url = URL.createObjectURL(new Blob(["\ufeff", csv], { type: "text/csv" }));
      Object.assign(document.createElement("a"), { href: url, download: `${(slide ?? "slide").replace(/[^\p{L}\p{N} ._-]+/gu, "-")} neighbourhoods.csv` }).click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (e) {
      say(e);
    }
  }
  async function everySlide() {
    try {
      // So that Undo on the project's page can take it back.
      await Promise.all([loadOrganised(project.id), loadTables(project.id)]);
      every = { ...$state.snapshot(ask), like: $state.snapshot(r.model) };
    } catch (e) {
      say(e);
    }
  }
  const coloured = $derived(!!r && viewer.page?.slide?.color_by?.column === r.column);
  const common = $derived(Object.entries(r?.classes ?? {}).sort((a, b) => b[1] - a[1]).map(([c]) => c));
  const select = (n) => act("selection.set", { query: { kind: "range", column: r.column, min: n, max: n } });
</script>

{#if may || r}
  <details class="fold-sec neighbourhoods" open={!!r}>
    <summary>Neighbourhoods</summary>
    {#if may}
      <p class="facts">Groups cells that have the same mix of classes around them.</p>
      {#if classes < 2}<p class="facts">The cells need classes first: use a detector that names them, or set gates and phenotypes on a multiplex slide.</p>{/if}
      <div class="form">
        {#if others.length}<label>Which groups <select bind:value={like}><option value="">New, learned on this slide</option>{#each others as m (title(m))}<option value={title(m)}>The {title(m)}</option>{/each}</select></label>{/if}
        {#if !like}
          <label>Nearest cells, itself among them <input type="number" min="3" max="100" step="1" bind:value={ask.near} /></label>
          <label>Groups (2 to {MOST_GROUPS}) <input type="number" min="2" max={MOST_GROUPS} step="1" bind:value={ask.groups} title="There is no right number: try a few, and keep the one whose groups you can name" /></label>
        {/if}
        <label>Cells to group <select bind:value={ask.within}><option value="">All cells</option>{#each outlined as c (c)}<option value={c}>In outlines of {c}</option>{/each}</select></label>
        <button class="solid" disabled={!ready || busy} onclick={group}>{busy ? "Grouping…" : "Group cells"}</button>
      </div>
    {/if}
    {#if r}
      <div class="result">
        {#if !r.current}<p class="stale" role="status">The cells or outlines have changed since they were grouped.{may ? " Group them again." : ""}</p>{/if}
        <h4>{r.learned_on ? `Groups as learned on ${r.learned_on}` : "Groups learned on this slide"}</h4>
        <div class="table-wrap"><table class="near" aria-label="What is around the cells of each group">
          <thead><tr><td class="facts">Group</td><td class="facts">Cells</td>{#each common.slice(0, MOST) as c (c)}<th scope="col">{c}</th>{/each}</tr></thead>
          <tbody>{#each r.groups as g, i (i)}
            <tr><th scope="row"><button class="quiet" title="{g.name}. Select its cells" aria-label="Select the cells of group {i + 1}" onclick={() => select(i + 1)}><i class="dot" style:background="rgb({g.color})"></i> {i + 1}</button></th>
              <td title="{g.cells.toLocaleString("en")} cells">{g.percent.toFixed(1)}%</td>
              {#each common.slice(0, MOST) as c (c)}{@const v = g.around[c] ?? 0}<td style:background="rgb(60 120 220 / {v * 0.007})">{v.toFixed(0)}%</td>{/each}</tr>
          {/each}</tbody>
        </table></div>
        <p class="facts">The classes of the cells around those of each group, themselves among them.{common.length > MOST ? ` These are the ${MOST} most common classes; the CSV has them all.` : ""}</p>
        {#if r.reach_um}<p class="facts">The {r.settings.near} nearest cells lie within {r.reach_um[0].toFixed(0)} µm for half of the cells, and within {r.reach_um[1].toFixed(0)} µm for 95%.</p>{/if}
        {#each r.notes as t (t)}<p class="facts">{t}</p>{/each}
        <p class="facts">{r.checked === "no" ? "No one has checked these cells or their classes." : "Whether a person checked these cells and their classes is not stated."}</p>
        <div class="acts">
          <button class="quiet" onclick={save}>Save groups as CSV</button>
          <button class="quiet" onclick={() => act("detections.color-by", { by: coloured ? "class" : r.column })}>{coloured ? "Colour cells by class" : "Colour cells by group"}</button>
          {#if several}<button class="quiet" title="The other slides of the project, into these groups or into new ones learned on all of them. The share of each goes into the patient data" onclick={everySlide}>Group every slide…</button>{/if}
          {#if may}<button class="quiet" title="The cells stay" onclick={() => act("spatial.remove-groups")}>Remove groups</button>{/if}
        </div>
      </div>
    {/if}
  </details>
{/if}
{#if every}<PatientData start="cells" may groups={every} show={(like) => act("spatial.group", { like, within: every.within })} onclose={() => (every = null)} />{/if}

<style>
  .result { margin-top: 14px; font-size: 14px; } .result p { margin: 2px 0; } h4 { margin: 14px 0 4px; font-size: 14px; }
  .stale { color: #f5a524; } .acts { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 10px; } .acts button { border: 1px solid var(--line); }
  .near { border-collapse: separate; border-spacing: 2px; font-size: 13px; font-variant-numeric: tabular-nums; } .near th { text-align: left; font-weight: 500; padding: 0 6px; white-space: nowrap; } .near thead th { white-space: normal; vertical-align: bottom; padding: 4px 6px; } .near td { padding: 4px 8px; border-radius: 4px; white-space: nowrap; }
</style>
