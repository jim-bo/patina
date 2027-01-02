<script>
  // The patient's findings: one line for each, with a button for every
  // image it is marked on. The one picked opens: its name, the images it
  // is not on yet, delete (which asks first: nothing brings a finding back,
  // nor an outline on a scan).
  import { findings, mine, imageOf, sizeOf, sizeSaid, scanOf, gone, pick, openFinding, goTo, draw, pickShape, setShape, outlineOn, place, placeOf, unplaced, change, remove, removeMark, without, unmeasured, unchecked, outlineHere, byLine, confirmPlace, SHAPES } from "../lib/findings.svelte.js";
  import { carry, looking, stopLooking } from "../lib/carry.svelte.js";
  import { canStart, interval, targets } from "../lib/carry.js";
  import { flip } from "../lib/flip.svelte.js";
  import { nameOf } from "../lib/images.svelte.js";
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
    const drawing = !!findings.drawing;
    if (drawing || onScreen.length !== 1) {
      pickShape(s.id);
      if (!drawing) tell(`${s.name} picked. Now press New finding on the ${onScreen.map(([, label]) => label).join(" or on the ")}.`);
    } else {
      setShape(s.id);
      draw(onScreen[0][0]);
    }
  }
  // Slides to put on the scan on screen, and the one chosen of several.
  const toPlace = $derived(route.scan ? unplaced() : []);
  let chosen = $state(null);
  const next = $derived(toPlace.find((s) => s.key === chosen) ?? toPlace[0]);
  // The other CTs a finding can be looked for on, from its outline on the
  // scan on screen or else its last one, and the one chosen of several.
  let target = $state({});
  function following(f) {
    // First what is on screen: an outline here is the better start.
    if (f.marks.some((m) => unchecked(m) && m.scan === route.scan)) return null;
    const marks = f.marks.filter((m) => canStart(m) && imageOf(m));
    const m = marks.find((x) => x.scan === route.scan) ?? marks.at(-1);
    const from = m && imageOf(m);
    const scans = targets(f, from, flip.patient?.scans ?? []);
    if (!scans.length) return null;
    // Named as seen from the scan on screen, as the finding's marks are.
    return { i: f.marks.indexOf(m), from: flip.scan ?? from, scans, to: scans.find((s) => s.key === target[f.id]) ?? scans[0] };
  }
  /// What to call the scan `to`, seen from the scan `from`.
  function called(from, to, scans) {
    if (to === flip.scan) return "CT on screen";
    const when = interval(from, to);
    const alike = scans.filter((s) => interval(from, s) === when).length > 1;
    return when && !alike ? `CT ${when}` : `CT “${nameOf(to)}”${when ? `, ${when}` : ""}`;
  }
  /// How a mark on another scan lies in time to the scan on screen.
  const since = (m) => (m.on === "scan" && m.scan !== route.scan && flip.scan && interval(flip.scan, imageOf(m))) || "";
  const where = (m) => [scanOf(m), since(m)].filter(Boolean).join(", ");
  const sized = (m) => (unchecked(m) ? "to check" : m.carried ? "place only" : sizeOf(m));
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
            {@const which = where(m)}
            {#if image}
              <span class="spot"><button class={{ gone: gone(m) }} aria-label="Go to {f.name} on the {image.label}{which && `, ${which}`}" title={gone(m) ? "Deleted from the slide" : [`Go to it on the ${image.label}${which && `, ${which}`}`, unchecked(m) ? "a place a program proposed, not checked" : m.carried ? "the place only, not outlined" : sizeSaid(m)].filter(Boolean).join(": ")} onclick={() => goTo(f, i)}><b>{image.label}</b>{gone(m) ? " deleted" : ` ${sized(m)}`}{#if which}<small>{which === "this scan" ? which : scanOf(m) ? `on ${which}` : which}</small>{/if}</button>{#if on && f.editable && f.marks.length > 1}<button class="drop" aria-label="Take the {image.label} outline off {f.name}" title="Take this outline off the finding" onclick={() => askOff(f, i)}><Icon name="close" size={13} /></button>{/if}</span>
            {/if}
          {/each}
        </div>
        {#if on && f.marks.some(placeOf)}<p class="facts">Placed by hand, so it shows roughly where the slide is from. The scan and the slide are not registered. Zoom into the box to open the slide.</p>{/if}
        {#if on}
          {#each f.marks as m, i (i)}
            {#if unchecked(m) && m.scan === route.scan}
              <div class="edit tocheck">
                <p class="facts">A program put the dashed circle here by laying the two CTs on each other. Look for {f.name} in and around it, on the slices above and below too, where the circle is not drawn. It may have changed or gone.{#if !m.carried.sure} <b>The surroundings look different on the two scans, so the place is less certain.</b>{/if}</p>
                {#if f.editable}
                  <button class="add" onclick={() => outlineHere(f, i)}><Icon name="pen" size={15} />{byLine(f) ? "Measure it here" : "Outline it here"}</button>
                  <button class="add" title="Keep the place without an outline. It has no size." onclick={() => confirmPlace(f, i)}><Icon name="check" size={15} />It is here, don't outline</button>
                  <button class="add" onclick={() => removeMark(f, i)}><Icon name="close" size={15} />Take the circle off</button>
                {/if}
              </div>
            {/if}
          {/each}
        {/if}
        {#if on && f.editable}
          {@const next = findings.canCarry ? following(f) : null}
          {@const job = looking[f.id]}
          <div class="edit">
            <div class="line"><input aria-label="Finding's name" maxlength="200" value={f.name} onchange={(e) => rename(f, e)} /><button class="icon" aria-label="Delete {f.name}" title="Delete the finding" onclick={() => ask(f)}><Icon name="trash" /></button></div>
            {#each without(f) as k (k.label)}<button class="add" onclick={() => outlineOn(k, f)}><Icon name="pen" size={15} />Outline it on the {k.label}</button>{/each}
            {#if job}
              <p class="facts" role="status">{job.state === "cancelling" ? "Stopping…" : job.message || "Waiting to start…"} {#if job.id}<button class="quiet" disabled={job.state === "cancelling"} onclick={() => stopLooking(f)}>Stop</button>{/if}</p>
            {:else if next}
              {#if next.scans.length > 1}<select aria-label="CT to find {f.name} on" value={next.to.key} onchange={(e) => (target[f.id] = e.currentTarget.value)}>{#each next.scans as s (s.key)}<option value={s.key}>{called(next.from, s, next.scans)}</option>{/each}</select>{/if}
              <button class="add" title="Lays the two CTs on each other and marks where to look. You then check the place." onclick={() => carry(f, next.i, next.to, called(next.from, next.to, next.scans))}><Icon name="search" size={15} />Find it on the {next.scans.length > 1 ? "CT chosen" : called(next.from, next.to, next.scans)}</button>
            {/if}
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
