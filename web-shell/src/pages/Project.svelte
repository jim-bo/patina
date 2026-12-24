<script>
  // A project's images, with a filter: scans and slides together, patient
  // by patient where the project has both, else one grid. Plain HTML from
  // the REST API; opening an image starts the viewer.
  import { untrack } from "svelte";
  import { href, go } from "../lib/router.svelte.js";
  import { ui } from "../lib/shell.svelte.js";
  import { images, loadImages, linkTo } from "../lib/images.svelte.js";
  import { hasOwn, publicSite, session } from "../lib/session.svelte.js";
  import { deleteProject } from "../lib/projects.svelte.js";
  import { cover } from "../lib/catalog.svelte.js";
  import { arrived, coming, fill } from "../lib/adding.svelte.js";
  import Picture from "../parts/Picture.svelte";

  let { id, project } = $props();
  let filter = $state("");
  // Again for each slide that comes in while the page is open.
  $effect(() => {
    void arrived(id);
    const p = id;
    untrack(() => void loadImages(p));
  });
  const onTheirWay = $derived(coming(id));

  // One's own project on a public site: slides come from the data catalog,
  // and it can be deleted, asked twice.
  const mine = $derived(hasOwn() && session.own.includes(id));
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
  const has = (s, q) => `${s.name} ${s.label}`.toLowerCase().includes(q);
  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    return images.patients
      .map((p) => (!q || p.name?.toLowerCase().includes(q) ? p : { ...p, scans: p.scans.filter((s) => has(s, q)), slides: p.slides.filter((s) => has(s, q)) }))
      .filter((p) => p.scans.length + p.slides.length);
  });
  const scans = $derived(images.scans.length);
  const count = $derived(shown.reduce((n, p) => n + p.scans.length + p.slides.length, 0));
  const total = $derived(images.scans.length + ui.slides.length);
  const how = (n, what) => `${n} ${what}${n === 1 ? "" : "s"}`;
</script>

{#snippet tile(i)}
  <li>
    <a class={["tile", i.kind]} href={linkTo(id, i)}>
      <Picture image={i} />
      {#if scans}<span class="kind">{i.label}</span>{/if}
      <span class="name">{i.name}{#if i.detail}<small>{i.detail}</small>{/if}</span>
    </a>
  </li>
{/snippet}

{#if images.missing === id}
<main class="page">
  <h1>This project isn't here</h1>
  <p role="alert">It may have been removed, or it isn't shared with you.</p>
  <p><a class="button primary" href={href.home()}>{publicSite() && !hasOwn() ? "All examples" : "Home"}</a></p>
</main>
{:else}
<main class="page">
  <h1>{project?.name ?? "Project"}</h1>
  {#if project?.description}<p class="muted">{project.description}</p>{/if}

  {#if mine}
    <div class="bar">
      <a class="button primary" href={href.catalog()} onclick={() => fill(id)}>Add slides from the data catalog</a>
      {#if sure}
        <span>Delete this project with all its annotations and notes? This can't be undone.</span>
        <button class="danger" onclick={remove}>Delete it</button>
        <button onclick={() => (sure = false)}>Keep it</button>
      {:else}
        <button class="ghost" onclick={() => (sure = true)}>Delete project</button>
      {/if}
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  {/if}

  <div class="bar" hidden={mine && ready && !total}>
    <label>
      <span class="sr-only">Filter {scans ? "images" : "slides"}</span>
      <input type="search" placeholder={scans ? "Filter images" : "Filter slides"} bind:value={filter} />
    </label>
    {#if ready}<span class="muted">{scans ? (filter.trim() ? `${count} of ${how(total, "image")}` : `${how(scans, "scan")}, ${how(ui.slides.length, "slide")}`) : `${count} of ${ui.slides.length} slides`}</span>{/if}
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

  {#if images.error}
    <p class="error" role="alert">{images.error}</p>
  {:else if !ready || (images.loading && !total)}
    <p class="muted" role="status">Loading images…</p>
  {:else if mine && !total}
    {#if !onTheirWay.length}<p class="muted">No slides yet. Add some from the data catalog: open a dataset there and tick the slides you want.</p>{/if}
  {:else if !scans}
    <ul class="grid">
      {#each shown.flatMap((p) => p.slides) as s (s.key)}{@render tile(s)}{/each}
    </ul>
  {:else}
    {#each shown as p (p.key)}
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
  {/if}
</main>
{/if}

<style>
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
  @media (max-width: 720px) { .patient .grid { grid-template-columns: 1fr 1fr; gap: 8px; } }
</style>
