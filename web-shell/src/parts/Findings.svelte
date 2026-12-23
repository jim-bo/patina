<script>
  // The patient's findings: one line for each, with a button for every
  // image it is marked on. The one picked opens: its name, the images it
  // is not on yet, delete.
  import { findings, mine, imageOf, sizeOf, gone, pick, goTo, draw, drawOn, change, remove, removeMark, without, SHAPES } from "../lib/findings.svelte.js";
  import { flip } from "../lib/flip.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import Icon from "./Icon.svelte";

  const onScreen = $derived([
    ...(route.scan && flip.scan ? [["scan", flip.scan.label]] : []),
    ...(route.slide && flip.slide ? [["slide", flip.slide.label]] : []),
  ]);
  function rename(f, e) {
    const name = e.currentTarget.value.trim();
    if (name && name !== f.name) change(f, { name });
    else e.currentTarget.value = f.name;
  }
</script>

{#if mine.list.length}
  <ul class="findings" aria-label="Findings">
    {#each mine.list as f (f.id)}
      {@const on = findings.picked === f.id}
      <li class={{ on }}>
        <button class="pickf" aria-pressed={on} onclick={() => pick(on ? null : f.id)}><i class="dot" style:background={f.color}></i><span>{f.name}</span></button>
        <div class="spots">
          {#each f.marks as m, i (i)}
            {@const image = imageOf(m)}
            {#if image}
              <span class="spot"><button class={{ gone: gone(m) }} aria-label="Go to {f.name} on the {image.label}" title={gone(m) ? "Deleted from the slide" : `Go to it on the ${image.label}`} onclick={() => goTo(f, i)}><b>{image.label}</b>{gone(m) ? " deleted" : ` ${sizeOf(m)}`}</button>{#if on && f.editable && f.marks.length > 1}<button class="drop" aria-label="Take the {image.label} outline off {f.name}" title="Take this outline off the finding" onclick={() => removeMark(f, i)}><Icon name="close" size={13} /></button>{/if}</span>
            {/if}
          {/each}
        </div>
        {#if on && f.editable}
          <div class="edit">
            <div class="line"><input aria-label="Finding's name" maxlength="200" value={f.name} onchange={(e) => rename(f, e)} /><button class="icon" aria-label="Delete {f.name}" title="Delete the finding" onclick={() => remove(f)}><Icon name="trash" /></button></div>
            {#each without(f) as { label, image } (label)}<button class="add" onclick={() => drawOn(image, f.id)}><Icon name="pen" size={15} />Outline it on the {label}</button>{/each}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
{:else}<p class="facts">Nothing marked yet. A finding can be outlined on the scan and on the slide, and stays one entry.</p>{/if}
{#if findings.canAdd}
  <div class="newfinding">
    <div class="seg" role="group" aria-label="Shape to draw">
      {#each SHAPES as s (s.id)}<button aria-pressed={findings.shape === s.id} aria-label={s.name} title={s.name} onclick={() => (findings.shape = s.id)}><Icon name={s.icon} size={18} /></button>{/each}
    </div>
    {#each onScreen as [kind, label] (kind)}<button class="add" onclick={() => draw(kind)}><Icon name="plus" size={15} />New finding on the {label}</button>{/each}
  </div>
{/if}
