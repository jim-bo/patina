<script>
  // One task: how it did, pictures, what to know, and where the numbers are from.
  import { results, picture, MARKS, SMALL, OVERLAP } from "./data.js";
  import { route } from "../lib/router.svelte.js";
  import Mark from "./Mark.svelte";
  import Nuclei from "./Nuclei.svelte";
  let { id } = $props();
  const t = $derived(results.tasks[id]);
  // Come here from an organ in the table: its own result goes first, because
  // the rest of the page may be about another organ.
  const organ = $derived(results.organs.find((o) => o.id === route.bench.organ));
  const own = $derived(id === "celltypes" ? results.classes[organ?.id] : null);
  const pc = (v) => Math.round(v * 100);
  const groups = $derived([...new Set(t.rows.map((r) => r.group))]);

  // The CT slice, with what Patina outlined on it.
  const ORGANS = { Liver: "#ffb37a", Spleen: "#ff8fb0", "Left kidney": "#6dffd6", "Right kidney": "#7fb4ff", Pancreas: "#ffe066", Aorta: "#ff6b6b", Colon: "#c9a0ff", "Small bowel": "#8fd14f" };
  let on = $state({ Liver: true, Spleen: true, "Left kidney": true, "Right kidney": true, Pancreas: true, Aorta: true });
  const outlines = () => import("./pictures.json").then((m) => m.default.ct);
  let swipe = $state(50);
  const file = (url) => url.split("/").slice(-2).join("/");
</script>

<div class="intro">
  <p class="mark"><Mark state={t.state} />{MARKS[t.state].word}</p>
  <h1>{t.title}</h1>
  <p>{t.lead}</p>
</div>

{#if id === "nuclei"}
  <Nuclei task={t} />
{:else}
  {#if own}
    <section class="box">
      <h2>{organ.id === "colon" ? "Colon" : organ.name}: accuracy {pc(own.value)}% (95% CI {pc(own.low)} to {pc(own.high)}%)</h2>
      <p>{SMALL} Small sample: {own.images} PanNuke images. {OVERLAP.confirmed} Confirmed training overlap: KongNet was trained on images from the same fields. The scores below are from the external test, on melanoma.</p>
    </section>
  {/if}
  <div class="two">
    <section>
      {#if t.rows.length}
        <h2>{t.chart}</h2>
        {#each groups as g (g)}
          {#if g}<h3>{g}</h3>{/if}
          <ul class="chart">
            {#each t.rows.filter((r) => r.group === g) as r (r.name)}
              <li class="line">
                <span><strong>{r.name}</strong>{#if r.note}<small class="muted">{r.note}{r.early ? ", small sample" : ""}</small>{/if}</span>
                <span class="amount">{#if r.value != null}<i><b style:width="{r.value * 100}%"></b></i>{/if}<small class={{ muted: r.value == null }}>{r.text}</small></span>
              </li>
            {/each}
          </ul>
        {/each}
        {#if t.axis}<p class="muted small">{t.axis}</p>{/if}
      {/if}
      {#if t.gap}<div class="box gap"><strong>{t.gap_title}</strong><p>{t.gap}</p></div>{/if}
    </section>
    <section>
      {#if id === "anatomy"}
        <div class="pic"><img src={picture("ct.jpg")} alt="CT of the abdomen, one axial slice" style:aspect-ratio="226 / 175">
          {#await outlines() then ct}
            <svg viewBox="0 0 226 175" aria-hidden="true">{#each Object.entries(ORGANS).filter(([n]) => on[n]) as [n, c] (n)}<path d={ct[n]} fill={c} fill-opacity=".26" stroke={c} stroke-width="1.1" />{/each}</svg>
          {:catch}{/await}
        </div>
        <div class="chips">{#each Object.entries(ORGANS) as [n, c] (n)}<button aria-pressed={!!on[n]} onclick={() => (on[n] = !on[n])}><span style:color={c} aria-hidden="true">●</span>{n}</button>{/each}</div>
        <p class="muted small">Patina’s segmentation on one slice. This scan was not scored. StageII-Colorectal-CT, CC BY 4.0.</p>
      {:else if id === "align"}
        <div class="pic"><img src={picture("pair-he.jpg")} alt="One section of pancreas: H&E on the left, multiplex on the right, registered"><img class="over" src={picture("pair-mx.jpg")} alt="" style:clip-path="inset(0 0 0 {swipe}%)"><span class="edge" style:left="{swipe}%"></span></div>
        <label class="swipe">Move to compare H&E with multiplex<input type="range" min="0" max="100" bind:value={swipe}></label>
        <p class="muted small">One section of pancreas, stained twice, registered by Patina. An easy pair: the same section, intact. Domanskyi 2025, CC BY 4.0.</p>
      {:else if t.image}
        <div class="pic"><img src={picture(t.image.file)} alt={t.image.alt}></div>
        <p class="muted small">{t.image.caption}</p>
      {/if}
    </section>
  </div>
{/if}

<section class="know">
  <h2>Limitations and notes</h2>
  <ul>
    {#each t.watch ?? [] as w (w)}<li>{w}</li>{/each}
    {#each t.reported ?? [] as r (r.text)}<li>{r.text}<small class="muted">{r.by}</small></li>{/each}
  </ul>
</section>
<section class="small muted">
  {#if t.how}<p>{t.how}</p>{/if}
  <p>Sources: {#each t.sources as s, i (s)}{i ? ", " : ""}<a href={s} target="_blank" rel="noopener">{file(s)}</a>{/each}. <a href="https://patina.bio/docs/evidence" target="_blank" rel="noopener">All methods and their evaluation</a></p>
</section>
