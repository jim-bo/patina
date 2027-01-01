<script>
  // The patient's findings: one line for each, with a button for every
  // image it is marked on. The one picked opens: its name, the images it
  // is not on yet, delete (which asks first: nothing brings a finding back,
  // nor an outline on a scan).
  import { findings, mine, imageOf, sizeOf, sizeSaid, scanOf, gone, pick, openFinding, goTo, draw, pickShape, setShape, outlineOn, place, placeOf, unplaced, change, remove, removeMark, without, unmeasured, SHAPES } from "../lib/findings.svelte.js";
  import { flip } from "../lib/flip.svelte.js";
  import { tell } from "../lib/shell.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import Icon from "./Icon.svelte";

  const onScreen = $derived([
    ...(route.scan && flip.scan ? [["scan", flip.scan.label]] : []),
    ...(route.slide && flip.slide ? [["slide", flip.slide.label]] : []),
  ]);
  // A shape draws at once where there is one image to draw on. With two, the
  // buttons below it say on which.
  const shape = $derived(SHAPES.find((s) => s.id === findings.shape));
  const inHand = (s) => s === shape && (onScreen.length > 1 || (!!findings.drawing && !findings.drawing.place));
  function choose(s) {
    if (findings.drawing || onScreen.length !== 1) {
      pickShape(s.id);
      if (!findings.drawing) tell(`${s.name} picked. Now press New finding on the ${onScreen.map(([, label]) => label).join(" or on the ")}.`);
    } else {
      setShape(s.id);
      draw(onScreen[0][0]);
    }
  }
  // Slides to put on the scan on screen, and the one chosen of several.
  const toPlace = $derived(route.scan ? unplaced() : []);
  let chosen = $state(null);
  const next = $derived(toPlace.find((s) => s.key === chosen) ?? toPlace[0]);
  function rename(f, e) {
    const name = e.currentTarget.value.trim();
    if (name && name !== f.name) change(f, { name });
    else e.currentTarget.value = f.name;
  }

  // The finding asked about, and what goes with it: an outline on a scan is
  // kept in the finding, one on a slide is an annotation and stays.
  let dialog = $state(null);
  let asking = $state(null);
  const listed = new Intl.ListFormat("en");
  function outlines(f, kind) {
    const marks = f.marks.filter((m) => m.on === kind && !gone(m));
    const labels = [...new Set(marks.map((m) => imageOf(m)?.label ?? (kind === "scan" ? "scan" : "slide")))];
    return { n: marks.length, where: listed.format(labels.map((l) => `the ${l}`)) };
  }
  function ask(f) {
    asking = { f, scan: outlines(f, "scan"), slide: outlines(f, "slide") };
    dialog.showModal();
  }
  /// Take one outline off. On a slide it stays as an annotation; one on a
  /// scan is nowhere else, so that asks first.
  function askOff(f, i) {
    const m = f.marks[i];
    if (m.on !== "scan") return removeMark(f, i);
    asking = { f, i, label: imageOf(m)?.label ?? "scan", which: scanOf(m), size: sizeSaid(m) };
    dialog.showModal();
  }
  function confirmed() {
    const { f, i } = asking;
    dialog.close();
    if (i === undefined) remove(f);
    else removeMark(f, i);
  }
</script>

{#if mine.list.length}
  <ul class="findings" aria-label="Findings">
    {#each mine.list as f (f.id)}
      {@const on = findings.picked === f.id}
      <li class={{ on }}>
        <button class="pickf" aria-pressed={on} onclick={() => (on ? pick(null) : openFinding(f))}><i class="dot" style:background={f.color}></i><span>{f.name}</span></button>
        <div class="spots">
          {#each f.marks as m, i (i)}
            {@const image = imageOf(m)}
            {@const which = scanOf(m)}
            {#if image}
              <span class="spot"><button class={{ gone: gone(m) }} aria-label="Go to {f.name} on the {image.label}{which && `, ${which}`}" title={gone(m) ? "Deleted from the slide" : [`Go to it on the ${image.label}${which && `, ${which}`}`, sizeSaid(m)].filter(Boolean).join(": ")} onclick={() => goTo(f, i)}><b>{image.label}</b>{gone(m) ? " deleted" : ` ${sizeOf(m)}`}{#if which}<small>{which === "this scan" ? which : `on ${which}`}</small>{/if}</button>{#if on && f.editable && f.marks.length > 1}<button class="drop" aria-label="Take the {image.label} outline off {f.name}" title="Take this outline off the finding" onclick={() => askOff(f, i)}><Icon name="close" size={13} /></button>{/if}</span>
            {/if}
          {/each}
        </div>
        {#if on && f.marks.some(placeOf)}<p class="facts">Placed by hand, so it shows roughly where the slide is from. The scan and the slide are not registered. Zoom into the box to open the slide.</p>{/if}
        {#if on && f.editable}
          <div class="edit">
            <div class="line"><input aria-label="Finding's name" maxlength="200" value={f.name} onchange={(e) => rename(f, e)} /><button class="icon" aria-label="Delete {f.name}" title="Delete the finding" onclick={() => ask(f)}><Icon name="trash" /></button></div>
            {#each without(f) as k (k.label)}<button class="add" onclick={() => outlineOn(k, f)}><Icon name="pen" size={15} />Outline it on the {k.label}</button>{/each}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{:else}<p class="facts">Nothing marked yet. A finding can be outlined on the scan and on the slide, and stays one entry.</p>{/if}
{#if unmeasured()}<p class="facts">This scan gives no pixel size, so outlines on it have no size.</p>{/if}
{#if findings.canAdd}
  <div class="newfinding">
    <div class="seg" role="group" aria-label="Shape to draw">
      {#each SHAPES as s (s.id)}<button aria-pressed={inHand(s)} aria-label={s.name} title={s.name} onclick={() => choose(s)}><Icon name={s.icon} size={18} /></button>{/each}
    </div>
    {#each onScreen as [kind, label] (kind)}<button class="add" title="Draws with: {shape.name}" onclick={() => draw(kind)}><Icon name={shape.icon} size={15} />New finding on the {label}</button>{/each}
    {#if next}
      {#if toPlace.length > 1}<select aria-label="Slide to place" value={next.key} onchange={(e) => (chosen = e.currentTarget.value)}>{#each toPlace as s (s.key)}<option value={s.key}>{s.name}</option>{/each}</select>{/if}
      <button class="add" title="Show where the slide is from. Zooming into its box then opens it." onclick={() => place(next)}><Icon name="plus" size={15} />Place {toPlace.length > 1 ? "this slide" : `the ${next.label} slide`} on the {flip.scan?.label ?? "scan"}</button>
    {/if}
  </div>
{/if}
<dialog class="ask" bind:this={dialog} aria-labelledby="ask-delete" onclose={() => (asking = null)}>
  {#if asking?.label}
    {@const { f, label, which, size } = asking}
    <h2 id="ask-delete">Delete the {label} outline of “{f.name}”?</h2>
    <p>{#if which}It is on {which}.{/if} {#if size}Its size: {size}.{/if} The finding and its other outlines stay. You can't undo this.</p>
    <div class="line"><button class="cancel" onclick={() => dialog.close()}>Cancel</button><button class="danger" onclick={confirmed}>Delete outline</button></div>
  {:else if asking}
    {@const { f, scan, slide } = asking}
    <h2 id="ask-delete">Delete “{f.name}”?</h2>
    <p>
      {#if scan.n}{scan.n === 1 ? "Its outline" : `Its ${scan.n} outlines`} on {scan.where} {scan.n === 1 ? "is" : "are"} deleted too.{/if}
      {#if slide.n}{slide.n === 1 ? "Its outline" : `Its ${slide.n} outlines`} on {slide.where} {slide.n === 1 ? "stays as an annotation" : "stay as annotations"}.{/if}
      You can't undo this.
    </p>
    <div class="line"><button class="cancel" onclick={() => dialog.close()}>Cancel</button><button class="danger" onclick={confirmed}>Delete finding</button></div>
  {/if}
</dialog>
