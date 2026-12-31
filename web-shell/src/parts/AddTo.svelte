<script>
  // Put slides of the data catalog in one of the person's own projects, or
  // in a new one, and with them the scans of the same patients that the site
  // offers. A dialog over the page, which closes once it is known where they
  // go: parts/Adding.svelte tells the rest.
  import { untrack } from "svelte";
  import { ownProjects } from "../lib/projects.svelte.js";
  import { add, fill } from "../lib/adding.svelte.js";
  import { scansOf } from "../lib/catalog.svelte.js";
  import Dialog from "./Dialog.svelte";
  import NewProject from "./NewProject.svelte";
  /// `slides`: { image, name }, all of one dataset. `to` is the project they
  /// go to, where that is known and only the scans are to be asked about.
  let { slides, to = null, onclose, onadded = () => {} } = $props();
  let dialog;

  let into = $state(untrack(() => to));
  /// What is offered; null until it is known.
  let offer = $state.raw(null);
  let unread = $state(false);
  let picked = $state({});
  untrack(() => scansOf(slides.map((s) => s.image)))
    .catch(() => ((unread = true), { patients: [] }))
    .then((o) => {
      offer = o;
      if (into) step(into);
    });

  const what = (n, one = "slide") => `${n} ${one}${n === 1 ? "" : "s"}`;
  const all = $derived((offer?.patients ?? []).flatMap((p) => p.scans.map((s) => s.series)));
  const chosen = $derived(all.filter((s) => picked[s]));
  const of = (p) => p.scans.filter((s) => picked[s.series]).length;
  const set = (scans, on) => (picked = { ...picked, ...Object.fromEntries(scans.map((s) => [s, on])) });
  const kinds = (p) => [...new Set(p.scans.map((s) => s.kind))].join(", ");

  /// The project is known. Where there is nothing to ask, that is all.
  function step(id) {
    into = id;
    if (offer && !offer.patients.length && !unread) {
      put();
      dialog?.close();
    }
  }
  function put() {
    add(into, slides, { dataset: offer?.dataset, series: chosen });
    fill(into);
    onadded();
    return true;
  }
</script>

{#if !into}
  <Dialog bind:this={dialog} title="Add {what(slides.length)} to my project" {onclose}>
    {#if ownProjects().length}
      <p class="muted">Which one?</p>
      <ul class="stack">
        {#each ownProjects() as p (p.id)}
          <li><button class="wide" onclick={() => step(p.id)}>{p.name}</button></li>
        {/each}
      </ul>
      <p class="muted">Or a new one:</p>
    {/if}
    <NewProject onmade={step} />
  </Dialog>
{:else}
  <Dialog bind:this={dialog} wide title="Add scans of the same {offer?.patients.length === 1 ? 'patient' : 'patients'}?" action="Add {what(slides.length)}{chosen.length ? ` and ${what(chosen.length, 'scan')}` : ''}" ready={!!offer} onsubmit={put} {onclose}>
    {#if !offer}
      <p class="muted" role="status">Looking for scans…</p>
    {:else if unread}
      <p class="error" role="alert">The list of scans could not be read just now. You can add the {slides.length === 1 ? "slide" : "slides"} now, and add {slides.length === 1 ? "it" : "them"} again later to bring the scans.</p>
    {:else}
      <p class="muted">Tick the scans you want. They open from the public archive they were published in.</p>
      {#if all.length > 1}<p><button type="button" onclick={() => set(all, chosen.length < all.length)}>{chosen.length < all.length ? `Tick all ${all.length}` : "Untick all"}</button></p>{/if}
      {#each offer.patients as p (p.case)}
        <details open={offer.patients.length === 1}>
          <summary>
            <input type="checkbox" aria-label="All scans of {p.case}" checked={of(p) === p.scans.length} indeterminate={of(p) > 0 && of(p) < p.scans.length} onclick={(e) => e.stopPropagation()} onchange={(e) => set(p.scans.map((s) => s.series), e.currentTarget.checked)} />
            <span class="grow"><strong>{p.case}</strong><small>{kinds(p)} · {of(p) ? `${of(p)} of ` : ""}{what(p.scans.length, "scan")}</small></span>
          </summary>
          <ul>
            {#each p.scans as s (s.series)}
              <li><label><input type="checkbox" checked={!!picked[s.series]} onchange={(e) => set([s.series], e.currentTarget.checked)} /><span>{s.kind} · {s.name}<small>{s.part ? `${s.part} · ` : ""}{what(s.images, "image")}</small></span></label></li>
            {/each}
          </ul>
        </details>
      {/each}
    {/if}
  </Dialog>
{/if}

<style>
  details { border: 1px solid var(--line); border-radius: 10px; margin: 0 0 8px; }
  summary { display: flex; align-items: center; gap: 10px; min-height: 44px; padding: 6px 12px; cursor: pointer; }
  summary::after { content: ""; width: 8px; height: 8px; margin: 0 4px 4px; border: solid var(--muted); border-width: 0 2px 2px 0; transform: rotate(45deg); flex: none; }
  details[open] > summary::after { transform: rotate(-135deg); margin: 4px 4px 0; }
  .grow { flex: 1; min-width: 0; }
  strong, span { overflow-wrap: anywhere; }
  ul { list-style: none; margin: 0; padding: 0 12px 6px; }
  .stack { padding: 0; }
  li label { flex-direction: row; align-items: center; gap: 10px; min-height: 44px; margin: 0; color: var(--text); font-size: 15px; }
  input { width: 22px; height: 22px; margin: 0; accent-color: var(--accent); flex: none; }
  small { display: block; color: var(--muted); font-size: 13px; }
</style>
