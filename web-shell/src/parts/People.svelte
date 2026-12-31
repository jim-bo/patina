<script>
  // Several people drew here: colour their shapes by class or by person,
  // show or hide each one's, and see where two of them differ, with a note
  // to talk each place over.
  import { ui, act, areaText, keys } from "../lib/shell.svelte.js";
  import { run, viewer } from "../lib/viewer.svelte.js";
  import { byPerson, called, compared, drew, isShown, loadPeople, personColor, several } from "../lib/people.svelte.js";
  import { viewOnly } from "../lib/session.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import Eye from "./Eye.svelte";
  import { draft } from "../lib/drafts.svelte.js";
  import NoteBox from "./NoteBox.svelte";
  let { done = () => {} } = $props();
  const theirs = (login) => (called(login) === "You" ? "your shapes" : `${called(login)}'s shapes`);
  $effect(() => {
    void ui.features;
    void keys.slide;
    loadPeople();
  });

  const two = $derived(drew.people.filter((p) => isShown(p.login)));
  const now = $derived(compared());
  let found = $state(null);
  let noting = $state(null);
  $effect(() => {
    void ui.features;
    if (!now) return void (found = null);
    let gone = false;
    const { first, second, class: c } = now;
    run("objects.differences", { first, second, ...(c && { class: c }) })
      .then((r) => gone || (found = r))
      .catch(() => gone || (found = null));
    return () => (gone = true);
  });
  $effect(() => {
    void route.slide;
    noting = null;
  });
  const classes = $derived([...new Set(ui.features.filter((f) => !f.properties?.catalogLayer).map((f) => f.properties?.classification?.name).filter(Boolean))].sort());
  const flip = () => act("view.differences", now ? { off: true } : { first: two[0].login, second: two[1].login });
  const only = (c) => act("view.differences", { first: now.first, second: now.second, class: c });
  const size = (a) => areaText(a.area_um2) || `${Math.round(a.area_px).toLocaleString()} px²`;
  const color = (login) => personColor(drew.people.find((p) => p.login === login) ?? { color: [168, 170, 178] });
  function go(a) {
    const [x0, y0, x1, y1] = a.rect, m = Math.max(x1 - x0, y1 - y0) * 0.3;
    act("view.set", { region: [x0 - m, y0 - m, x1 + m, y1 + m] });
    done();
  }
  async function discuss(a, text, mentions) {
    const ok = await act("notes.post", { text, mentions, anchor: { region: a.rect } });
    if (ok) noting = null;
    return ok;
  }
</script>
{#if several()}
  <div class="seg" role="group" aria-label="Colour shapes by">
    <button aria-pressed={!byPerson()} disabled={!!now} onclick={() => act("view.color-by", { by: "class" })}>By class</button>
    <button aria-pressed={byPerson()} disabled={!!now} onclick={() => act("view.color-by", { by: "person" })}>By person</button>
  </div>
  <ul class="people" aria-label="Who drew here">
    {#each drew.people as p (p.login)}
      {@const on = isShown(p.login)}
      <li class="line"><i class="dot" style:background={personColor(p)}></i><span>{called(p.login)}</span><small>{p.annotations.toLocaleString()}</small><Eye {on} label={theirs(p.login)} flip={() => act("view.person", { login: p.login, on: !on })} /></li>
    {/each}
  </ul>
  <label class="check"><input type="checkbox" checked={!!now} disabled={!now && two.length !== 2} onchange={flip} /> Show where {two.length === 2 ? "they" : "two people"} differ</label>
  {#if !now && two.length !== 2}<p class="facts">Show just two people's shapes to compare them.</p>{/if}
  {#if now && found}
    <section class="differ" aria-label="Where they differ">
      {#if classes.length > 1}
        <label class="facts">Compare <select value={now.class ?? ""} onchange={(e) => only(e.currentTarget.value)}><option value="">all their areas</option>{#each classes as c (c)}<option>{c}</option>{/each}</select></label>
      {/if}
      {#if found.dice === null}<p class="facts">Neither has outlined an area here{now.class ? " with this class" : ""}.</p>
      {:else}
        <p><b>{Math.round(found.dice * 100)}% overlap</b> <small title="Twice the area both outlined, over the sum of what each did. It says how far they agree, not who is right.">Dice</small></p>
        <p class="facts">Both outlined {size(found.both)}. What only one did is filled in, in their colour.</p>
        <ul class="anns" aria-label="Outlined by one of them">
          {#each found.areas as a (a.rect.join())}
            <li>
              <div class="line"><button onclick={() => go(a)}><i class="dot" style:background={color(a.login)}></i><span>Only {called(a.login) === "You" ? "you" : called(a.login)}</span><small>{size(a)}</small></button>
              {#if !viewOnly()}<button class="quiet" onclick={() => (go(a), (noting = a.rect.join()))}>Discuss</button>{/if}</div>
              {#if noting === a.rect.join()}<NoteBox draft={draft(`area ${a.rect.join()}`)} label="Write a note about this area" placeholder="What should they look at?" send="Add note" ready={!!viewer.page?.slide} oncancel={() => { draft(`area ${a.rect.join()}`).text = ""; noting = null; }} onsend={(t, m) => discuss(a, t, m)} />{/if}
            </li>
          {:else}<li class="facts">They differ only along the edges.</li>{/each}
        </ul>
        {#if found.more_areas}<p class="facts">{found.more_areas} smaller areas aren't listed.</p>{/if}
      {/if}
      {#if found.without_area}<p class="facts">{found.without_area === 1 ? "1 line or point is" : `${found.without_area} lines and points are`} not compared.</p>{/if}
    </section>
  {/if}
{/if}
