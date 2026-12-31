<script module>
  // Where the page was when a result was opened, for Back.
  let left = null;
</script>

<script>
  // Every kind of image, what was tested on it, and two tables of it all.
  import { onMount } from "svelte";
  import { route, href, readdress } from "../lib/router.svelte.js";
  import { results, picture, MARKS } from "./data.js";
  import Mark from "./Mark.svelte";

  const type = $derived(results.types.find((t) => t.id === route.bench.type) ?? results.types[0]);
  const byOrgan = $derived(route.bench.by === "organ");
  let sheet;
  const leave = (e) => {
    if (e.target.closest?.("a")) left = { at: location.hash, y: scrollY, top: sheet.scrollTop, x: sheet.scrollLeft };
  };
  onMount(() => {
    if (left?.at !== location.hash) return;
    sheet.scrollTo(left.x, left.top);
    // After the browser's own try, which comes before the page is this long.
    const y = left.y;
    requestAnimationFrame(() => requestAnimationFrame(() => scrollTo(0, y)));
  });

  // A phone has the kinds in a row that scrolls: the one chosen is in view.
  const seen = (node) => node.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: "nearest", inline: "center" });
  const show = (at) => readdress(href.bench(null, { type: route.bench.type, by: route.bench.by, ...at }));
  const early = (c) => c.state === "early";
  // A cell read aloud says its row and column too.
  const spoken = (organ, task, c) => `${organ}, ${task}: ${[c.text, early(c) && "small sample", c.note, c.set].filter(Boolean).join(", ")}`;
</script>

<svelte:document onclickcapture={leave} />

<div class="intro">
  <h1>How will it do on my images?</h1>
  <p class="muted">See how the methods in Patina did on images with a known answer: what they got right, what they missed, and what nobody has tested.</p>
</div>

<section>
  <h2>What kind of image do you have?</h2>
  <div class="types" {@attach seen}>
    {#each results.types as t (t.id)}
      <button class="type" aria-pressed={t === type} onclick={() => show({ type: t.id })}><img src={picture(t.image)} alt=""><span>{t.name}</span></button>
    {/each}
  </div>
  <p class="muted small">The mark on each says how strong the evidence is, not how good the method is.</p>
  <ul class="tasks">
    {#each type.tasks as id (id)}
      {@const t = results.tasks[id]}
      <li><a class="task" href={href.bench(id)}><strong>{t.name}</strong><span class="grow">{t.line}</span><span class="mark"><Mark state={type.marks[id]} />{MARKS[type.marks[id]].word}</span></a></li>
    {/each}
  </ul>
  {#if type.picture}<p class="muted small">Picture: {type.picture}</p>{/if}
</section>

<section class="box">
  <h2>What the marks mean</h2>
  <dl>
    {#each Object.entries(MARKS).filter(([, m]) => m.say) as [id, m] (id)}
      <div><dt><Mark state={id} size={16} />{m.word}</dt><dd>{m.say}.</dd></div>
    {/each}
  </dl>
</section>

<section>
  <h2>Everything at a glance</h2>
  <div class="seg" role="group" aria-label="Table">
    <button aria-pressed={!byOrgan} onclick={() => show({ by: null })}>By image type</button>
    <button aria-pressed={byOrgan} onclick={() => show({ by: "organ" })}>By organ and cancer</button>
  </div>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (a keyboard scrolls it) -->
  <div class="sheet" bind:this={sheet} tabindex="0" role="region" aria-label={byOrgan ? "Methods by organ and cancer" : "Methods by image type"}>
    {#if byOrgan}
      <table class="organs">
        <thead><tr><td></td>{#each results.columns as c (c.task)}<th scope="col">{c.name}<small>{c.image}</small></th>{/each}</tr></thead>
        {#each results.organs as o (o.id)}
          <tbody>
            <tr>
              <th scope="row">{o.name}{#if o.about}<small>{o.about}</small>{/if}</th>
              {#each results.columns as { task, name } (task)}
                {@const c = o.cells[task]}
                <td>
                  {#if c && ["gap", "wait"].includes(c.state)}
                    <span class="muted">{c.text}</span>
                  {:else if c}
                    <a aria-label={spoken(o.name, name, c)} href={href.bench(task, { organ: o.id })} class={{ score: ["ok", "early"].includes(c.state), early: early(c) }}>
                      <b>{c.text}</b>{#if early(c)}<small>small sample</small>{/if}{#if c.note}<small>{c.note}</small>{/if}{#if c.set}<small>{c.set}</small>{/if}
                    </a>
                  {:else}<span class="muted" aria-label="No method does this here">–</span>{/if}
                </td>
              {/each}
            </tr>
            {#each o.kinds as k (k.name)}
              <tr class="kind">
                <th scope="row">{k.name}</th>
                <td><a aria-label={spoken(`${o.name}, ${k.name}`, "Find nuclei", { ...k, note: `found ${k.found}`, set: k.count })} href={href.bench("nuclei", { organ: o.id })} class={["score", { early: early(k) }]}><b>{k.text}</b>{#if early(k)}<small>small sample</small>{/if}<small>found {k.found}</small><small>{k.count}</small></a></td>
                <td colspan={results.columns.length - 1}></td>
              </tr>
            {/each}
          </tbody>
        {/each}
      </table>
    {:else}
      <table>
        <thead><tr><td></td>{#each results.types as t (t.id)}<th scope="col">{t.name}</th>{/each}</tr></thead>
        <tbody>
          {#each results.glance as g (g.name)}
            <tr>
              <th scope="row">{g.name}</th>
              {#each results.types as t (t.id)}
                {@const c = g.cells[t.id]}
                <td>{#if c}<a class="dot" href={href.bench(c.task)} title={MARKS[c.state].word} aria-label="{g.name}, {t.name}: {MARKS[c.state].word}"><Mark state={c.state} size={20} /></a>{:else}<span class="muted" aria-label="No method for this">–</span>{/if}</td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
  {#if byOrgan}
    <div class="notes small">
      <p><strong>Compare only scores with the same set name.</strong> <span class="muted">Each set was marked by different people, so a gap between two sets may come from the marking, not from the cancer.</span></p>
      <p class="muted"><span class="early">Small sample</span> means fewer than 15 patients, or 50 images or fewer from a set that names no patients. Two numbers give the lowest and highest of the three methods. “Found” is the share of the marked nuclei that they found. “Right type” is the share of the found nuclei that KongNet gave the right one of five types. KongNet and Cellpose-SAM learned from other images of PanNuke, which may flatter them.</p>
      <p class="muted">“Not split yet” means it was tested, but the score for this organ alone still has to be worked out. A dash means no method does this for that organ. A score of 1 is perfect. For “Predict an outcome”, 0.5 is chance.</p>
      <p class="muted">Slide quality and alignment have too few patients per organ so far, and writing is not split. Immunostains, multiplex, spatial transcriptomics, MRI and PET have no scores to split.</p>
    </div>
  {:else}
    <p class="muted small">A dash means that Patina has no method for that kind of image.</p>
  {/if}
</section>
