<script module>
  // Where the page was when a result was opened, for Back.
  let left = null;
</script>

<script>
  // Every kind of image, what was tested on it, and two tables of it all.
  import { onMount } from "svelte";
  import { route, href, readdress } from "../lib/router.svelte.js";
  import { results, picture, MARKS, METHODS, SMALL, OVERLAP } from "./data.js";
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
  const used = new Set([...results.types.flatMap((t) => Object.values(t.marks)), ...results.glance.flatMap((g) => Object.values(g.cells).map((c) => c.state))]);
  const marks = Object.entries(MARKS).filter(([id, m]) => m.say && used.has(id));
  const ids = Object.keys(METHODS);
  const overlap = (id, g) => (g?.confirmed.includes(id) ? "confirmed" : results.table.overlap.includes(id) ? "possible" : "");
  // A number read aloud says its row, column and signs too.
  const spoken = (row, what, value, small, seen) => [`${row}, ${what}: ${value}`, small && "small sample", seen && `${seen} training overlap`].filter(Boolean).join(", ");
</script>

<svelte:document onclickcapture={leave} />

<div class="intro">
  <h1>Method performance by image type and tissue</h1>
  <p class="muted">How the methods in Patina score against reference annotations, and what has not been evaluated. No pathologist or radiologist has reviewed these results.</p>
</div>

<section>
  <h2>Image type</h2>
  <div class="types" {@attach seen}>
    {#each results.types as t (t.id)}
      <button class="type" aria-pressed={t === type} onclick={() => show({ type: t.id })}><img src={picture(t.image)} alt=""><span>{t.name}</span></button>
    {/each}
  </div>
  <div class="legend">
    <h3>Level of evidence, not how well the method did</h3>
    <dl>{#each marks as [id, m] (id)}<div><dt><Mark state={id} />{m.word}</dt><dd>{m.say}</dd></div>{/each}</dl>
  </div>
  <ul class="tasks">
    {#each type.tasks as id (id)}
      {@const t = results.tasks[id]}
      <li><a class="task" href={href.bench(id)}><strong>{t.name}</strong><span class="mark"><Mark state={type.marks[id]} />{MARKS[type.marks[id]].word}</span><span class="grow">{t.lines?.[type.id] ?? t.line}</span></a></li>
    {/each}
  </ul>
  {#if type.picture}<p class="muted small">Picture: {type.picture}</p>{/if}
</section>

<section>
  <h2>Summary</h2>
  <div class="seg" role="group" aria-label="Table">
    <button aria-pressed={!byOrgan} onclick={() => show({ by: null })}>By image type</button>
    <button aria-pressed={byOrgan} onclick={() => show({ by: "organ" })}>By organ and tumour</button>
  </div>
  {#if byOrgan}
    <p>Nucleus detection and classification on H&E.</p>
    <ul class="signs small">
      <li><b>{SMALL}</b> Small sample: under 15 patients, or up to 50 images without patient IDs</li>
      <li><b>{OVERLAP.possible}</b> Possible training overlap: a training set doesn’t name its patients</li>
      <li><b>{OVERLAP.confirmed}</b> Confirmed training overlap: trained on images from the same fields</li>
      <li><b>○</b> Not evaluated</li>
    </ul>
  {/if}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (a keyboard scrolls it) -->
  <div class={["sheet", byOrgan && "whole"]} bind:this={sheet} tabindex="0" role="region" aria-label={byOrgan ? "Scores by organ and tumour" : "Evidence by image type"}>
    {#if byOrgan}
      {#snippet row(g, o, r, kind)}
        {@const name = kind ? `${o.name}, ${r.name}` : r.name}
        <tr class={{ kind, small: r.early }}>
          <th scope="row">{r.name}{#if r.about}<small>{r.about}</small>{/if}</th>
          <td class="n">{r.n}{#if r.early}<b class="sign" aria-label="small sample">{SMALL}</b>{/if}</td>
          {#each ids as id (id)}
            <td><a aria-label={spoken(name, `F1 of ${METHODS[id].name}`, r.f1[id].toFixed(2), r.early, overlap(id, g))} href={href.bench("nuclei", { organ: o.id })}>{r.f1[id].toFixed(2)}</a></td>
          {/each}
          <td class="n class">{#if r.class}{r.class_n}<b class="sign" aria-label="small sample">{SMALL}</b>{/if}</td>
          <td class="class">
            {#if r.class}<a aria-label={spoken(name, "accuracy of classification", `${Math.round(r.class * 100)}%`, true, "confirmed")} href={href.bench("celltypes", { organ: o.id })}>{Math.round(r.class * 100)}%</a><small class="under" aria-hidden="true">{r.class_n} {SMALL}</small>
            {:else if !kind && !r.kinds?.some((k) => k.class)}<span class="muted" role="img" aria-label="Not evaluated">○</span>{/if}
          </td>
        </tr>
      {/snippet}
      <table class="organs">
        <thead>
          <tr><td rowspan="2"></td><th scope="col" rowspan="2">n</th><th scope="colgroup" colspan={ids.length}>Detection, F1</th><th scope="colgroup" colspan="2" class="class">Cell class</th></tr>
          <tr>{#each ids as id (id)}<th scope="col">{METHODS[id].name}{overlap(id) ? ` ${OVERLAP.possible}` : ""}</th>{/each}<th scope="col" class="n class">n</th><th scope="col">KongNet {OVERLAP.confirmed}<span>accuracy</span></th></tr>
        </thead>
        {#each results.table.groups as g (g.set)}
          <tbody>
            <tr class="set"><th scope="rowgroup" colspan={ids.length + 4}>{g.set}<small>n = {g.unit}{g.unit === "images" ? ", no patient IDs" : ""}{#if g.confirmed.length}. {OVERLAP.confirmed} {g.confirmed.map((id) => METHODS[id].name).join(", ")}{/if}</small></th></tr>
            {#each g.rows as o (o.id)}
              {@render row(g, o, o, false)}
              {#each o.kinds ?? [] as k (k.name)}{@render row(g, o, k, true)}{/each}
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
                <td>{#if c}<a class="dot" href={href.bench(c.task)} title={MARKS[c.state].word} aria-label="{g.name}, {t.name}: {MARKS[c.state].word}"><Mark state={c.state} size={20} /></a>{/if}</td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>
  {#if byOrgan}
    <p class="muted small">Compare organs only within one dataset, because annotation protocols differ. Classification: accuracy among detected nuclei, with n in PanNuke images.</p>
    <h3>Evaluated in one organ, or in few</h3>
    <ul class="singles">
      {#each results.singles as x (x.task)}
        <li><a href={href.bench(x.task)}><strong>{results.tasks[x.task].name}</strong><span>{x.organ}</span><span>{x.text}<small class="muted">{x.note}</small></span></a></li>
      {/each}
    </ul>
  {:else}
    <p class="muted small">The marks are explained at the top of the page. Blank: Patina has no method for it.</p>
  {/if}
</section>
