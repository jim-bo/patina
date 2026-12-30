<script>
  // The questions a project's page asks before it changes something: a name,
  // which dataset, which tags, and what to put back from the trash.
  import { tagWords } from "../lib/phi.js";
  import * as o from "../lib/organise.svelte.js";
  import Dialog from "./Dialog.svelte";
  /// `ask`: { what: "name", title, action, label, was, save } to name
  /// something; { what: "project", project }; { what: "dataset", slides };
  /// { what: "tags", slides }; { what: "trash" }.
  let { ask, onclose, ondone = () => {} } = $props();
  const { org } = o;

  // What the dialog starts from; it is made anew for each question.
  // svelte-ignore state_referenced_locally
  const { what, slides = [], project } = ask;
  let dialog;
  // svelte-ignore state_referenced_locally
  let name = $state(ask.was ?? project?.name ?? "");
  let description = $state(project?.description ?? "");
  let group = $state(project?.access?.group);
  const movable = project && o.mayManage(project) && o.groups().length > 1;

  const saved = (ok) => (ok && ondone(), ok);
  const saveName = async () => saved(await ask.save(name.trim()));
  const saveProject = async () =>
    saved(await o.editProject(project, { name: name.trim(), description: description.trim(), ...(movable && group !== project.access.group && { group }) }));
  const newDataset = async () => saved(await o.makeDataset(name.trim(), slides));
  async function into(d) {
    if (saved(await o.link(d, slides))) dialog.close();
  }

  // ---- tags: on all of the slides, on some, or on none ----
  const has = (s, t) => (s.tags ?? []).some((x) => x.toLowerCase() === t.toLowerCase());
  const were = Object.fromEntries(org.tags.map((t) => [t.name, slides.filter((s) => has(s, t.name)).length]));
  let picked = $state({});
  const on = (t) => picked[t] ?? (were[t] === slides.length && slides.length > 0);
  const some = (t) => picked[t] === undefined && were[t] > 0 && were[t] < slides.length;
  const changed = $derived(!!name.trim() || Object.entries(picked).some(([t, v]) => were[t] !== (v ? slides.length : 0)));
  const saveTags = async () => {
    const add = Object.keys(picked).filter((t) => picked[t] && were[t] < slides.length);
    if (name.trim()) add.push(name.trim());
    return saved(await o.tagSlides(slides, add, Object.keys(picked).filter((t) => !picked[t] && were[t] > 0)));
  };

  // ---- the trash ----
  let trash = $state(null);
  let failed = $state(null);
  const read = () => o.readTrash().then((t) => (trash = t.sort((a, b) => b.deleted_at.localeCompare(a.deleted_at)))).catch((e) => (failed = e.message));
  if (what === "trash") read();
  async function putBack(e) {
    if (await o.putBack(e)) ondone();
    await read();
  }
  const kindOf = (e) => (e.kind === "prediction" ? "prediction layer" : e.kind);
  const when = (at) => {
    const d = new Date(at);
    return Number.isNaN(+d) ? at : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  };
</script>

{#snippet wrong()}{#if org.error}<p class="error" role="alert">{org.error}</p>{/if}{/snippet}

{#if what === "name"}
  <Dialog title={ask.title} action={ask.action} ready={!!name.trim() && name.trim() !== ask.was} onsubmit={saveName} {onclose}>
    <label>{ask.label}<input bind:value={name} maxlength="200" required /></label>
    {@render wrong()}
  </Dialog>
{:else if what === "project"}
  <Dialog title="Edit project" action="Save" ready={!!name.trim()} onsubmit={saveProject} {onclose}>
    <label>Name<input bind:value={name} maxlength="200" required /></label>
    <label>Description<textarea bind:value={description} rows="3"></textarea></label>
    {#if movable}
      <label>Group<select bind:value={group}>{#each new Set([project.access.group, ...o.groups()]) as g (g)}<option>{g}</option>{/each}</select></label>
      {#if group !== project.access.group}<p class="muted">The people in {group} will see this project, and those in {project.access.group} no longer. Whoever it is shared with still will.</p>{/if}
    {/if}
    {@render wrong()}
  </Dialog>
{:else if what === "dataset"}
  <Dialog bind:this={dialog} title="Add {o.slidesOf(slides.length)} to a dataset" action="Make dataset" ready={!!name.trim()} onsubmit={newDataset} {onclose}>
    {#if org.datasets.length}
      <p class="muted">Which one? A slide can be in several.</p>
      <ul class="stack">
        {#each org.datasets as d (d.id)}<li><button class="wide" type="button" disabled={org.busy} onclick={() => into(d)}>{d.name}</button></li>{/each}
      </ul>
    {/if}
    <label>{org.datasets.length ? "Or a new one" : "Name of the new dataset"}<input bind:value={name} maxlength="200" /></label>
    {@render wrong()}
  </Dialog>
{:else if what === "tags"}
  <Dialog title="Tags on {slides.length === 1 ? slides[0].name : o.slidesOf(slides.length)}" action="Save tags" ready={changed} onsubmit={saveTags} {onclose}>
    {#each org.tags as t (t.id)}
      <label class="pick"><input type="checkbox" checked={on(t.name)} indeterminate={some(t.name)} onchange={(e) => (picked[t.name] = e.currentTarget.checked)} /><span>{tagWords(t.name)}{#if some(t.name)}<small class="muted"> on {were[t.name]} of {slides.length}</small>{/if}</span></label>
    {/each}
    <label>New tag<input bind:value={name} maxlength="100" /></label>
    {@render wrong()}
  </Dialog>
{:else}
  <Dialog title="Trash" cancel="Close" {onclose}>
    {#if failed}<p class="error" role="alert">{failed}</p>
    {:else if !trash}<p class="muted" role="status">Reading the trash…</p>
    {:else if !trash.length}<p class="muted">The trash is empty. Slides, datasets, tags and prediction layers you remove from this project come here.</p>
    {:else}
      <ul class="rows">
        {#each trash as e (e.id)}
          <li><span class="grow">{e.name}<small class="muted">{kindOf(e)} · {when(e.deleted_at)}</small></span>
            <button type="button" aria-label="Put back {kindOf(e)} {e.name}" disabled={org.busy} onclick={() => putBack(e)}>Put back</button></li>
        {/each}
      </ul>
    {/if}
    {@render wrong()}
  </Dialog>
{/if}

<style>
  .pick { flex-direction: row; align-items: center; gap: 10px; min-height: 36px; margin: 0; color: var(--text); font-size: 15px; }
  .pick input { width: 20px; height: 20px; margin: 0; accent-color: var(--accent); flex: none; }
  .pick span { overflow-wrap: anywhere; }
  .rows li { flex-wrap: nowrap; align-items: center; }
  .rows small { display: block; }
  .grow { overflow-wrap: anywhere; }
</style>
