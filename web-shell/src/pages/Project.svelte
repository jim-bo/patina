<script>
  // A project in three tabs, which one filter of its patients goes across:
  // what is known of them (Summary), a row for each (Patients), and its
  // images. The images are scans and slides together, patient by patient
  // where the project has both, else one grid. Who may change the
  // project organises it here too: its name, datasets, tags, slides and
  // trash (lib/organise.svelte.js). Plain HTML from the REST API; opening an
  // image starts the viewer.
  import { untrack } from "svelte";
  import { href, go, route } from "../lib/router.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import { nameOf, images, loadImages, linkTo } from "../lib/images.svelte.js";
  import { hasOwn, publicSite, session } from "../lib/session.svelte.js";
  import { deleteProject } from "../lib/projects.svelte.js";
  import { cover } from "../lib/catalog.svelte.js";
  import { arrived, coming, fill } from "../lib/adding.svelte.js";
  import { isMultiplex } from "../lib/multiplexqc.svelte.js";
  import * as o from "../lib/organise.svelte.js";
  import { hf, loadAccount, closed } from "../lib/huggingface.svelte.js";
  import { pts, filtering as choosing, clearFilters, loadTables, loadSummary, loadList, question, order } from "../lib/patients.svelte.js";
  import { sharing, sharingOn, loadSharing, faces } from "../lib/sharing.svelte.js";
  import { newFrom, newWords } from "../lib/news.svelte.js";
  import { finishedBy, independent, loadReading } from "../lib/reading.svelte.js";
  import AskAccess from "../parts/AskAccess.svelte";
  import Face from "../parts/Face.svelte";
  import Icon from "../parts/Icon.svelte";
  import Organise from "../parts/Organise.svelte";
  import NoPatientData from "../parts/NoPatientData.svelte";
  import OldCounts from "../parts/OldCounts.svelte";
  import PatientData from "../parts/PatientData.svelte";
  import Measured from "../parts/Measured.svelte";
  import PatientFilter from "../parts/PatientFilter.svelte";
  import PatientSummary from "../parts/PatientSummary.svelte";
  import PatientTable from "../parts/PatientTable.svelte";
  import { PHI, tagWords } from "../lib/phi.js";
  import PhiChip from "../parts/PhiChip.svelte";
  import Picture from "../parts/Picture.svelte";
  import MultiplexQc from "../parts/MultiplexQc.svelte";
  import ScanRuns from "../parts/ScanRuns.svelte";
  import Share from "../parts/Share.svelte";
  import Patient from "./Patient.svelte";

  let { id, project } = $props();
  let filter = $state("");
  // Again for each slide that comes in while the page is open.
  $effect(() => {
    void arrived(id);
    const p = id;
    untrack(() => void loadImages(p));
  });

  $effect(() => {
    const p = id;
    untrack(() => loadAccount(p)).catch(() => {});
  });
  // ---- patients ----
  // A view-only site answers no questions about patients.
  const withPatients = $derived(!publicSite() && images.project === id && (images.scans.length + ui.slides.length > 0 || pts.tables?.length > 0));
  const tab = $derived(publicSite() ? "images" : route.tab);
  const TABS = [["summary", "Summary"], ["patients", "Patients"], ["images", "Images"]];
  /// The patient data dialog: which of its steps it starts at.
  let dataAt = $state(null);
  $effect(() => {
    const p = id;
    // Images that come or go change who the patients are.
    void images.patients;
    if (!publicSite()) untrack(() => void loadTables(p));
  });
  const known = $derived(pts.project === id && !!pts.tables?.length);
  let typing;
  $effect(() => {
    void question(), images.patients;
    if (!known) return;
    clearTimeout(typing);
    typing = setTimeout(() => untrack(() => loadSummary()), 120);
    return () => clearTimeout(typing);
  });
  let listing;
  $effect(() => {
    void order(), images.patients;
    if (!known || tab !== "patients") return;
    clearTimeout(listing);
    listing = setTimeout(() => untrack(() => loadList()), 120);
    return () => clearTimeout(listing);
  });
  const fits = $derived(known && choosing() ? (pts.fits?.images ?? new Set()) : null);
  /// Tables that were published for its studies and are not here yet.
  const offered = $derived(known && pts.missing.some((m) => m.published?.length));

  // ---- organising ----
  const { org } = o;
  const canOrganise = $derived(o.mayOrganise(project));
  const ALL = { kind: "all" };
  let scope = $state(ALL);
  let ticked = $state([]);
  let ask = $state(null);
  /// A phone's list of datasets and tags, folded until asked for.
  let listed = $state(false);
  $effect(() => {
    const [p, may] = [id, canOrganise];
    untrack(() => {
      if (org.project !== p) [scope, ticked, ask] = [ALL, [], null];
      if (may) o.loadOrganised(p).catch((e) => (org.error = e.message));
    });
  });
  const dataset = $derived(scope.kind === "dataset" ? org.datasets.find((d) => d.id === scope.id) : null);
  const tag = $derived(scope.kind === "tag" ? org.tags.find((t) => t.name.toLowerCase() === scope.name.toLowerCase()) : null);
  // What was shown may be gone, or be called something else.
  $effect(() => {
    if (ready && org.project === id && ((scope.kind === "dataset" && !dataset) || (scope.kind === "tag" && !tag))) scope = ALL;
  });
  const go2 = (to) => ([scope, ticked, listed] = [to, [], false]);
  const scopeName = $derived(dataset?.name ?? (tag && tagWords(tag.name)) ?? ({ unsorted: "Unsorted", nopatient: "Without a patient" }[scope.kind] ?? "All slides"));
  const unsorted = $derived(ui.slides.filter((s) => o.inScope(s, { kind: "unsorted" })).length);
  // What no patient's count or row has: images that name none.
  const NOBODY = { kind: "nopatient" };
  const alone = $derived({ slides: ui.slides.filter((s) => !s.case).length, scans: images.scans.filter((s) => !s.patient).length });
  function showAlone() {
    clearFilters();
    filter = "";
    go2(NOBODY);
    go(href.tab(id, "images"));
  }
  const chosen = $derived(ui.slides.filter((s) => ticked.includes(s.id)));
  // On a public site, the scans that came with the slides can go again.
  const goes = (i) => i.kind === "slide" || (mine && !!i.of);
  const chosenScans = $derived(images.scans.filter((s) => ticked.includes(s.key)));
  // Why a button for the ticked images can't be pressed.
  const nothing = $derived(chosen.length || chosenScans.length ? undefined : "Tick a slide first");
  const noSlides = $derived(nothing ?? (chosenScans.length ? "This is for slides only: untick the scans" : undefined));
  const notOne = $derived(noSlides ?? (chosen.length > 1 ? "Tick one slide to rename it" : undefined));
  const idOf = (i) => (i.kind === "scan" ? i.key : i.id);
  const tick = (i) => (ticked = ticked.includes(idOf(i)) ? ticked.filter((t) => t !== idOf(i)) : [...ticked, idOf(i)]);
  const done = () => (ticked = []);
  const clear = async (work) => (await work) && done();
  const naming = (title, was, action, label, save) => (ask = { what: "name", title, was, action, label, save });
  const renameThing = (kind, thing) =>
    naming(`Rename ${thing.name}`, thing.name, "Rename", "Name", async (name) => {
      const ok = await o.renameThing(kind, thing, name);
      if (ok && kind === "tag") scope = { kind, name };
      return ok;
    });
  function keys(e) {
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.key.toLowerCase() !== "z" || !canOrganise || ask || e.target.closest?.("input, textarea")) return;
    e.preventDefault();
    e.shiftKey ? o.redo() : o.undo();
  }
  // Said for a few seconds; what went wrong stays until it is closed.
  $effect(() => {
    if (!org.said) return;
    const t = setTimeout(() => (org.said = null), 8000);
    return () => clearTimeout(t);
  });
  const onTheirWay = $derived(coming(id));

  // One's own project on a public site: slides come from the data catalog.
  const mine = $derived(hasOwn() && session.own.includes(id));
  let sharingNow = $state(false);
  $effect(() => {
    if (project && sharingOn()) untrack(() => (loadSharing(id), loadReading(id)));
  });
  /// Deleting the project is asked twice.
  let sure = $state(false);
  let error = $state(null);
  async function remove() {
    try {
      await deleteProject(id);
      go(href.home());
    } catch (e) {
      error = e.message;
    }
  }

  const ready = $derived(images.project === id);
  const has = (s, q) => `${s.name} ${s.label} ${PHI[s.phi]?.chip ?? ""}`.toLowerCase().includes(q);
  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    return images.patients
      .map((p) => (scope.kind === "all" ? p : { ...p, scans: scope.kind === "nopatient" ? p.scans.filter((s) => !s.patient) : [], slides: p.slides.filter((s) => o.inScope(s, scope)) }))
      .map((p) => (fits ? { ...p, scans: p.scans.filter((s) => fits.has(s.key)), slides: p.slides.filter((s) => fits.has(s.key)) } : p))
      .map((p) => (!q || p.name?.toLowerCase().includes(q) ? p : { ...p, scans: p.scans.filter((s) => has(s, q)), slides: p.slides.filter((s) => has(s, q)) }))
      .filter((p) => p.scans.length + p.slides.length);
  });
  const scans = $derived(images.scans.length);
  // What the scans are: whole studies in a server's archive, single series
  // on a view-only site.
  const scanCount = $derived.by(() => {
    const studies = images.scans.filter((s) => s.key.startsWith("study:")).length;
    const parts = [];
    if (studies) parts.push(studies === 1 ? "1 study" : `${studies} studies`);
    if (scans > studies) parts.push(`${scans - studies} series`);
    return parts.join(", ");
  });
  const count = $derived(shown.reduce((n, p) => n + p.scans.length + p.slides.length, 0));
  const total = $derived(images.scans.length + ui.slides.length);
  // A slide without a chip is not a slide without patient information.
  const unchecked = $derived(shown.flatMap((p) => p.slides).filter((s) => s.phi === "not_checked").length);
  const filtering = $derived(!!filter.trim() || scope.kind !== "all" || !!fits);
  // Many patients come a page at a time.
  const MOST = 60;
  // The last of them can be the images without a patient.
  const moreOf = (all, most) => {
    const next = all.slice(most, most + MOST), named = next.filter((p) => p.name).length;
    const patients = named && `${named} more of ${all.filter((p) => p.name).length} patients`;
    return "Show " + [patients, named < next.length && "the images without a patient"].filter(Boolean).join(", and ");
  };
  let most = $state(MOST);
  $effect(() => {
    void [id, filter, scope, fits];
    most = MOST;
  });
  const how = (n, what) => `${n} ${what}${n === 1 ? "" : "s"}`;
</script>

<svelte:window onkeydown={keys} />

{#snippet place(to, name, count)}
  {@const now = scope.kind === to.kind && scope.id === to.id && scope.name === to.name}
  <li><button aria-current={now ? "true" : undefined} onclick={() => go2(to)}><span class="grow">{name}</span><span class="muted">{count}</span></button></li>
{/snippet}

{#snippet tile(i)}
  <li>
    <a class={["tile", i.kind]} href={linkTo(id, i)}>
      <Picture image={i} />
      {#if scans}<span class="kind">{i.label}</span>{/if}
      <span class="name">{nameOf(i)}{#if i.phi}<small><PhiChip standing={i.phi} /></small>{/if}{#if i.detail}<small>{i.detail}</small>{/if}{#if !scans && i.case}<small>Case: {i.case}</small>{/if}{#if i.tags?.length}<small>{i.tags.map(tagWords).join(", ")}</small>{/if}{#if i.kind === "slide" && newFrom(id, i.id).length}<small class="new">{newWords(newFrom(id, i.id))}</small>{/if}{#if i.kind === "slide" && independent(id) && finishedBy(i.id)}<small>Finished: {finishedBy(i.id)}</small>{/if}</span>
    </a>
    {#if canOrganise && goes(i)}<label class="tick"><input type="checkbox" aria-label="Tick {i.name}" checked={ticked.includes(idOf(i))} onchange={() => tick(i)} /></label>{/if}
  </li>
{/snippet}

{#if images.missing === id}
<main class="page">
  <h1>This project isn't here</h1>
  <p role="alert">It may have been removed, or it isn't shared with you.</p>
  <AskAccess project={id} />
  <p><a class="button primary" href={href.home()}>{publicSite() && !hasOwn() ? "All examples" : "Home"}</a></p>
</main>
{:else}
<main class="page">
  <div class="title">
    <h1>{project?.name ?? "Project"}</h1>
    {#if project && sharingOn()}
      {@const all = faces(sharing.project === id ? sharing.now : null)}
      <button class="share" onclick={() => (sharingNow = true)}>
        <span class="faces">{#each all.slice(0, 4) as p (p.login)}<Face person={p} />{/each}{#if all.length > 4}<span class="more">+{all.length - 4}</span>{/if}</span>
        <span>Share</span>{#if project.requests}<em aria-label="{project.requests} asked for access">{project.requests}</em>{/if}
      </button>
    {/if}
  </div>
  {#if project?.description}<p class="muted">{project.description}</p>{/if}
  {#if independent(id)}<p class="muted">Read independently: on each slide, people who annotate see each other's outlines and notes once they have finished it.</p>{/if}

  {#if closed(id).length}
    <p class="own" role="status"><span class="grow">You can't see some of these slides yet: their publisher asks each person to accept terms with their own Hugging Face account.</span> <button class="primary" onclick={() => (hf.asked = true)}>Get access…</button></p>
  {/if}

  {#if canOrganise}
    <div class="bar">
      {#if mine}<a class="button primary" href={href.catalog()} onclick={() => fill(id)}>Add slides and scans from the data catalog</a>{/if}
      {#if sure}
        <span>Delete this project with all its annotations and notes? This can't be undone.</span>
        <button class="danger" onclick={remove}>Delete it</button>
        <button onclick={() => (sure = false)}>Keep it</button>
      {:else}
        <button class="ghost" onclick={() => (ask = { what: "project", project })}>Edit project</button>
        <button class="ghost" onclick={() => (ask = { what: "trash" })}>Trash</button>
        {#if o.mayManage(project)}<button class="ghost" onclick={() => (sure = true)}>Delete project</button>{/if}
        <span class="past" role="group" aria-label="History">
          <button aria-label="Undo" title={org.done.length ? `Undo ${org.done.at(-1).label}` : "Nothing to undo"} disabled={!org.done.length || org.busy} onclick={o.undo}><Icon name="undo" /></button>
          <button aria-label="Redo" title={org.undone.length ? `Redo ${org.undone.at(-1).label}` : "Nothing to redo"} disabled={!org.undone.length || org.busy} onclick={o.redo}><Icon name="redo" /></button>
        </span>
      {/if}
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  {/if}

  {#if withPatients}
    <nav class="tabs" aria-label="Parts of the project">
      {#each TABS as [t, name] (t)}<a href={href.tab(id, t)} aria-current={tab === t ? "page" : undefined}>{name}</a>{/each}
      {#if known}<button class="ghost" onclick={() => (dataAt = "tables")}>Patient data…</button>{/if}
    </nav>
  {/if}

  {#if tab !== "images"}
    {#if pts.error}<p class="error" role="alert">{pts.error}</p>{/if}
    {#if route.patient}
      {#key route.study + route.patient}<Patient project={id} id={route.patient} study={route.study} />{/key}
    {:else if !pts.tables || !ready}
      {#if images.error}<p class="error" role="alert">{images.error}</p>{:else}<p class="muted" role="status">Loading patients…</p>{/if}
    {:else if !known}
      <NoPatientData may={canOrganise} onadd={(at) => (dataAt = at)} onimages={() => go(href.tab(id, "images"))} />
    {:else}
      <PatientFilter />
      {#if alone.slides + alone.scans}<p class="offered">{[alone.slides && how(alone.slides, "slide"), alone.scans && how(alone.scans, "scan")].filter(Boolean).join(" and ")} {alone.slides + alone.scans === 1 ? "has no patient and is" : "have no patient and are"} not counted here. <button onclick={showAlone}>{alone.slides + alone.scans === 1 ? "Show it" : "Show them"}</button></p>{/if}
      <OldCounts may={canOrganise} />
      <Measured />
      {#if offered && canOrganise}<p class="offered">Data was also published for other patients of this project. <button onclick={() => (dataAt = "published")}>Add published data…</button></p>{/if}
      {#if tab === "patients"}<PatientTable project={id} />{:else if pts.sum}<PatientSummary project={id} />{/if}
    {/if}
  {:else}
  {#if fits || (known && choosing())}<PatientFilter />{/if}
  <div class={{ sided: canOrganise && total }}>
  {#if canOrganise && total}
    <nav class={["side", { listed }]} aria-label="Datasets and tags">
      <button class="show" aria-expanded={listed} onclick={() => (listed = !listed)}><span class="grow">Show: {scopeName}</span><Icon name={listed ? "up" : "down"} /></button>
      <div class="lists">
        <ul>{@render place(ALL, "All slides", ui.slides.length)}{#if scope.kind === "nopatient" || (known && alone.slides + alone.scans)}{@render place(NOBODY, "Without a patient", alone.slides + alone.scans)}{/if}</ul>
        <h2>Datasets</h2>
        <ul>
          {#each org.datasets as d (d.id)}{@render place({ kind: "dataset", id: d.id }, d.name, d.slide_count)}{/each}
          {#if org.datasets.length}{@render place({ kind: "unsorted" }, "Unsorted", unsorted)}{/if}
        </ul>
        <button class="ghost" onclick={() => naming("New dataset", "", "Make dataset", "Name", (name) => o.makeDataset(name))}>New dataset</button>
        <h2>Tags</h2>
        <ul>{#each org.tags as t (t.id)}{@render place({ kind: "tag", name: t.name }, tagWords(t.name), t.slide_count)}{/each}</ul>
        {#if !org.tags.length}<p class="muted small">Tick slides to tag them.</p>{/if}
      </div>
    </nav>
  {/if}
  <div class="main">
  {#if !publicSite() && images.project === id && images.scans.some((s) => s.key.startsWith("study:"))}{#key id}<ScanRuns project={id} may={canOrganise} />{/key}{/if}
  {#if !publicSite() && images.project === id && ui.slides.some(isMultiplex)}{#key id}<MultiplexQc project={id} may={canOrganise} />{/key}{/if}
  {#if dataset || tag}
    {@const [kind, thing] = dataset ? ["dataset", dataset] : ["tag", tag]}
    <div class="bar here">
      <strong class="grow">{dataset ? thing.name : tagWords(thing.name)}</strong>
      <button class="ghost" onclick={() => renameThing(kind, thing)}>Rename {kind}</button>
      <button class="ghost" title="Its slides stay in the project" disabled={org.busy} onclick={() => o.deleteThing(kind, thing)}>Delete {kind}</button>
    </div>
  {/if}

  {#if scope.kind === "nopatient"}
    <div class="bar here"><strong class="grow">Without a patient</strong><button class="ghost" onclick={() => go2(ALL)}>Show all images</button></div>
  {/if}

  <div class="bar" hidden={mine && ready && !total}>
    <label>
      <span class="sr-only">Filter {scans ? "images" : "slides"}</span>
      <input type="search" placeholder={scans ? "Filter images" : "Filter slides"} bind:value={filter} />
    </label>
    {#if ready}<span class="muted" role="status">{scans ? (filtering ? `${count} of ${how(total, "image")}` : `${scanCount}, ${how(ui.slides.length, "slide")}`) : `${count} of ${ui.slides.length} slides`}</span>{/if}
    {#if ready && unchecked}<span class="muted unchecked">{unchecked === 1 ? "1 slide has" : `${unchecked} slides have`} not been checked for patient information (PHI)</span>{/if}
  </div>

  {#if onTheirWay.length}
    <ul class="grid coming" aria-label="Slides being added">
      {#each onTheirWay as s (s.image)}
        <li class="tile">
          <img src={cover(s.image)} alt="" />
          <span class="kind">{s.state === "adding" ? "Adding…" : "Waiting"}</span>
          <span class="name">{s.name}</span>
        </li>
      {/each}
    </ul>
  {/if}

  {#if canOrganise && total}
    <!-- There before anything is ticked, with every button, so that ticking
         a slide moves none of the others (#937). -->
    <div class="bar ticked">
      <span class="grow" role="status">{[chosen.length && how(chosen.length, "slide"), chosenScans.length && how(chosenScans.length, "scan")].filter(Boolean).join(" and ") || "Nothing"} ticked</span>
      <button disabled={!!noSlides} title={noSlides} onclick={() => (ask = { what: "dataset", slides: chosen })}>Add to dataset</button>
      {#if dataset}<button disabled={!!noSlides || org.busy} title={noSlides} onclick={() => clear(o.link(dataset, chosen, true))}>Take out of {dataset.name}</button>{/if}
      <button disabled={!!noSlides} title={noSlides} onclick={() => (ask = { what: "tags", slides: chosen })}>Tags</button>
      <button disabled={!!noSlides} title={noSlides} onclick={() => (ask = { what: "case", slides: chosen })}>Set case</button>
      <button disabled={!!notOne} title={notOne} onclick={() => naming("Rename slide", chosen[0].name, "Rename", "Name", (name) => o.renameSlide(chosen[0], name))}>Rename slide</button>
      <button disabled={!!nothing || org.busy} title={nothing} onclick={() => clear(o.removeImages(chosen, chosenScans))}>Remove from project</button>
      <button class="ghost" disabled={!!nothing} title={nothing} onclick={done}>Untick all</button>
    </div>
  {/if}

  {#if images.error}
    <p class="error" role="alert">{images.error}</p>
  {:else if !ready || (images.loading && !total)}
    <p class="muted" role="status">Loading images…</p>
  {:else if mine && !total}
    {#if !onTheirWay.length}<p class="muted">No slides yet. Add some from the data catalog: open a dataset there and tick the slides you want.</p>{/if}
  {:else if canOrganise && !total}
    <p class="muted">No slides yet. Add them in the Mac app, which can open files on your computer and on this server.</p>
  {:else if filtering && !count}
    <p class="muted">{fits ? "No images of these patients here." : "No slides here."} {fits ? "Drop a filter above to see more." : filter.trim() ? "Change the filter, or show all slides." : scope.kind === "nopatient" ? "Every slide and scan has a patient." : "Tick slides under All slides to put them here."}</p>
  {:else if !scans}
    <ul class="grid">
      {#each shown.flatMap((p) => p.slides) as s (s.key)}{@render tile(s)}{/each}
    </ul>
  {:else}
    {#each shown.slice(0, most) as p (p.key)}
      <section class="patient" aria-label={p.name ?? "Images"}>
        <header>
          <h2>{p.name ?? (shown.length > 1 ? "Other images" : "Scans and slides")}</h2>
          {#if p.scans.length && p.slides.length}<a class="button" href={href.beside(id, p.slides[0].id, p.scans[0].key)}>Open side by side</a>{/if}
        </header>
        <ul class="grid">
          {#each [...p.scans, ...p.slides] as i (i.kind + i.key)}{@render tile(i)}{/each}
        </ul>
      </section>
    {/each}
    {#if shown.length > most}<p><button onclick={() => (most += MOST)}>{moreOf(shown, most)}</button></p>{/if}
  {/if}

  {#if canOrganise && total}<p class="muted small more">{mine ? "" : "To add slides, "}{mine ? "To" : "or"} change a slide's values or pixel size, use the Mac app.</p>{/if}
  </div>
  </div>
  {/if}
</main>
{#if dataAt}<PatientData start={dataAt} may={canOrganise} onclose={() => (dataAt = null)} />{/if}
{#if sharingNow && project}<Share {project} onclose={() => (sharingNow = false)} />{/if}
{#if ask}<Organise {ask} onclose={() => (ask = null)} ondone={done} />{/if}
{#if org.project === id && !ask && (org.error || org.said)}
  <div class="said" role={org.error ? "alert" : "status"}>
    <span class={["grow", { error: org.error }]}>{org.error ?? org.said.text}</span>
    {#if !org.error && org.said.undo}<button onclick={o.undo}>Undo</button>{/if}
    <button class="ghost" aria-label="Close" onclick={() => (org.said = org.error = null)}><Icon name="close" size={16} /></button>
  </div>
{/if}
{/if}

<style>
  .own { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px; background: var(--panel); border: 1px solid var(--accent); border-radius: 10px; padding: 10px 14px; }
  .own .grow { flex: 1 1 16rem; } .own button { min-height: 44px; }
  .offered { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 10px 14px; margin: 0 0 14px; }
  .title { display: flex; align-items: flex-start; gap: 12px; }
  .title + p { margin-top: 0; } .title { margin-bottom: 10px; } .title h1 { margin: 0; flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .share { display: flex; align-items: center; gap: 8px; flex: none; min-height: 40px; }
  .faces { display: flex; align-items: center; } .faces > :global(* + *) { margin-left: -5px; }
  .more { font-size: 12px; color: var(--muted); padding-left: 12px; }
  .share em { min-width: 18px; padding: 0 5px; border-radius: 9px; background: #6ea8fe; color: #0b1626; font: 650 12px/18px system-ui; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .share { min-height: 44px; } .faces > :global(:nth-child(n + 3)) { display: none; } }
  .new { color: #6ea8fe; font-weight: 600; }
  .tick { position: absolute; left: 0; top: 0; padding: 10px; cursor: pointer; }
  .tick input { width: 22px; height: 22px; margin: 0; accent-color: var(--accent); }
  .grid li { position: relative; }
  /* The tick has the corner that says what an image is. */
  .grid li:has(.tick) .kind { left: 42px; }
  .past { margin-left: auto; display: flex; gap: 6px; } .past button { padding: 6px 8px; display: grid; }
  .side ul { list-style: none; margin: 0; padding: 0; }
  .side li button { display: flex; gap: 8px; width: 100%; text-align: left; background: transparent; border-color: transparent; padding: 7px 10px; }
  .side li button:hover { background: var(--raised); }
  .side li button[aria-current="true"] { background: var(--accent-bg); } .side [aria-current="true"] .muted { color: inherit; }
  .side h2 { margin: 18px 10px 6px; }
  .side .ghost { margin: 4px 0 0; }
  .show { display: none; }
  .here .grow { font-size: 17px; overflow-wrap: anywhere; }
  .ticked { position: sticky; top: var(--top); z-index: 4; background: var(--bg); padding: 8px 0; gap: 8px; }
  .ticked .grow { flex: 1 0 11em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ticked button { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .more { margin: 20px 0 0; }
  .said { position: fixed; z-index: 31; left: calc(50% + var(--rail) / 2); transform: translateX(-50%); bottom: calc(var(--tabs) + 16px); width: max-content; max-width: min(520px, calc(100vw - var(--rail) - 24px)); display: flex; align-items: center; gap: 10px; padding: 10px 10px 10px 16px; background: var(--raised); border: 1px solid var(--line); border-radius: 10px; box-shadow: 0 6px 24px #000a; }
  .said .grow { overflow-wrap: anywhere; } .said .ghost { border-color: transparent; display: grid; place-items: center; }
  @media (min-width: 900px) { .sided { display: grid; grid-template-columns: 210px minmax(0, 1fr); column-gap: 28px; } }
  @media (max-width: 899px) {
    .side { margin-bottom: 14px; }
    .show { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 44px; text-align: left; }
    .side:not(.listed) .lists { display: none; }
    .side li button, .side .ghost { min-height: 44px; align-items: center; }
  }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .bar button, .bar .button, .said button { min-height: 44px; } .past button { min-width: 44px; place-items: center; } .here .grow { flex: 1 0 100%; }
    /* One line that scrolls sideways, as it stays on top of the slides. */
    .ticked { flex-wrap: nowrap; overflow-x: auto; gap: 6px; } .ticked > * { flex: none; } .ticked .grow { flex: none; min-width: 7em; } }
  .patient { background: var(--panel); border: 1px solid var(--line); border-radius: 12px; padding: 14px; margin-bottom: 14px; }
  .patient header { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 16px; margin-bottom: 12px; }
  .patient h2 { flex: 1; margin: 0; font-size: 17px; text-transform: none; letter-spacing: 0; color: var(--text); overflow-wrap: anywhere; }
  .button { min-height: 38px; }
  .tile { position: relative; }
  .coming { margin-bottom: 12px; }
  .coming img { opacity: 0.45; }
  .kind { position: absolute; left: 8px; top: 8px; background: #0d0f10d9; color: #fff; font: 650 12.5px/1 system-ui; padding: 5px 8px; border-radius: 6px; }
  .danger { border-color: #ff8a80; color: #ff8a80; }
  small { display: block; color: var(--muted); }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .patient .grid { grid-template-columns: 1fr 1fr; gap: 8px; } }
</style>
