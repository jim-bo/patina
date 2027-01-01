<script>
  // Finding nuclei: a row for each organ, and more about the one chosen.
  import { route, href, readdress } from "../lib/router.svelte.js";
  import { results, METHODS, SMALL, OVERLAP, range } from "./data.js";
  import Outlined from "./Outlined.svelte";
  let { task } = $props();

  const ids = Object.keys(METHODS);
  const organs = results.organs.filter((o) => results.nuclei[o.id]).map((o) => ({ ...o, ...results.nuclei[o.id] }));
  const scored = organs.filter((o) => o.state === "ok");
  const word = { ok: "", early: ` ${SMALL} small sample`, few: " (too few)" };
  const o = $derived(organs.find((x) => x.id === route.bench.organ) ?? organs[0]);
  const choose = (id) => readdress(href.bench("nuclei", { organ: id }));

  // On a phone the details are above the chart: go to them.
  let details;
  function look(id) {
    choose(id);
    if (details.getBoundingClientRect().bottom < innerHeight * 0.3) details.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  }

  const [LOW, HIGH] = [0.5, 1.02];
  const x = (v) => `${(((v - LOW) / (HIGH - LOW)) * 100).toFixed(1)}%`;
  const TICKS = [0.5, 0.6, 0.7, 0.8, 0.9, 1];
  let originals = $state(false);

  const two = (v) => v.toFixed(2);
  const pc = (v) => `${Math.round(v * 100)}%`;
  const sets = [...new Set(scored.map((r) => r.set))];
  const people = results.people;
  const pictured = (id) => ["breast", "skin"].includes(id);
</script>

<div class="two nuclei">
  <div class="pick">
    <label class="tissue">Organ
      <select value={o.id} onchange={(e) => choose(e.target.value)}>
        {#each organs as x (x.id)}<option value={x.id}>{x.name}{word[x.state]}</option>{/each}
      </select>
    </label>
  </div>

  <section class="all">
    <h2>{task.chart}</h2>
    <p class="key">{#each ids as id (id)}<span><svg width="14" height="14" viewBox="-7 -7 14 14" aria-hidden="true"><path d={METHODS[id].shape} fill={METHODS[id].colour} /></svg>{METHODS[id].name}</span>{/each}</p>
    <div class="chart">
      {#each sets as set (set)}
      <h3>{set}</h3>
      {#each scored.filter((r) => r.set === set) as r (r.id)}
        <button class="line" aria-pressed={r.id === o.id} onclick={() => look(r.id)} aria-label="{r.name}: {ids.map((id) => `${METHODS[id].name} ${r.methods[id].f1.toFixed(2)}`).join(', ')}">
          <span><strong>{r.name}</strong><small class="muted">{r.count}</small></span>
          <span class="track dots">
            {#each TICKS as t (t)}<i style:left={x(t)}></i>{/each}
            {#each ids as id, i (id)}
              {@const m = r.methods[id]}
              <b style="left:{x(m.low)};width:{((m.high - m.low) / (HIGH - LOW)) * 100}%;top:{8 + i * 15}px;background:{METHODS[id].colour}"></b>
              <svg width="14" height="14" viewBox="-7 -7 14 14" style="left:{x(m.f1)};top:{2 + i * 15}px"><path d={METHODS[id].shape} fill={METHODS[id].colour} /></svg>
              {#if originals}<svg width="16" height="16" viewBox="-8 -8 16 16" style="left:{x(m.original)};top:{1 + i * 15}px"><circle r="6" fill="none" stroke="#fff" stroke-width="1.6" /></svg>{/if}
            {/each}
          </span>
        </button>
      {/each}
      {/each}
      <div class="line scale" aria-hidden="true"><span></span><span class="track">{#each TICKS as t (t)}<span style:left={x(t)}>{t.toFixed(1)}</span>{/each}</span></div>
    </div>
    <p class="muted small">{task.axis} {organs.length - scored.length} organs with small samples are in the menu only.</p>
    <label class="check"><input type="checkbox" bind:checked={originals}><span>Show the original programs, at their own settings, as rings</span></label>
  </section>

  <section class="one" aria-live="polite" bind:this={details}>
    <h2>{o.name}{#if o.about}<small class="muted">{o.about}</small>{/if}</h2>
    {#if o.state === "few"}
      <div class="box gap"><strong>Only {o.count}: too few for a score</strong></div>
    {:else}
      <p>{#if o.state === "early"}<strong>{SMALL} Small sample.</strong>{" "}{/if}{o.set}, {o.count}.</p>
      <table class="scores">
        <thead><tr><td></td><th scope="col">F1 (95% CI)</th><th scope="col">Recall</th><th scope="col">Precision</th></tr></thead>
        <tbody>
          {#each ids as id (id)}
            {@const m = o.methods[id]}
            <tr><th scope="row"><svg width="14" height="14" viewBox="-8 -8 16 16" aria-hidden="true"><path d={METHODS[id].shape} fill={METHODS[id].colour} /></svg>{METHODS[id].name}{m.overlap && ` ${OVERLAP[m.overlap]}`}</th><td>{two(m.f1)} <small>({two(m.low)}–{two(m.high)})</small></td><td>{pc(m.found)}</td><td>{pc(m.right)}</td></tr>
          {/each}
        </tbody>
      </table>
      {#if ids.some((id) => o.methods[id].overlap === "confirmed")}
        <p class="muted small">{OVERLAP.confirmed} Confirmed training overlap: trained on images from the same fields. Likely overestimates performance.</p>
      {:else}
        <p class="muted small">{OVERLAP.possible} Possible training overlap: a training set doesn’t name its patients. May overestimate performance.</p>
      {/if}
      {#if o.kinds?.length}
        <p>F1 by tumour type: {#each o.kinds as k, i (k.name)}{i ? "; " : ""}{k.name.toLowerCase()} {k.text} ({k.count}{k.state === "early" ? ` ${SMALL}` : ""}){/each}.</p>
      {/if}
      {#if o.methods[ids[0]].worst != null}<p>Lowest-scoring tenth of images: mean F1 of each method {range(ids.map((id) => o.methods[id].worst))}.</p>{/if}
      {#if o.others?.length}
        <p>Other datasets: {#each o.others as k, i (k.name)}{i ? "; " : ""}{k.name}, F1 {k.text} ({k.count}{k.tuned.length ? `; the threshold of ${k.tuned.join(" and ")} was chosen on 10 of these images` : ""}){/each}. Not comparable with the scores above.</p>
      {/if}
      {#if o.id === "breast"}<p>Interobserver agreement: mean F1 {people.mean} between six pathologists (range {people.low} to {people.high}, up to {people.images} images of NuCLS).</p>{/if}
      {#if pictured(o.id)}
        <h3>Example images, {o.id === "breast" ? "NuCLS" : "PUMA"}</h3>
        <Outlined organ={o.id} />
      {:else}
        <div class="box gap"><p>{#if o.set === "OCELOT"}These images come from <a href="https://zenodo.org/records/8417503" target="_blank" rel="noopener">OCELOT</a>, which allows research use only, so they aren’t shown here.{" "}{/if}Example images are available for breast and skin.</p>
          <p class="chips"><button onclick={() => choose("breast")}>Breast</button><button onclick={() => choose("skin")}>Skin</button></p></div>
      {/if}
    {/if}
  </section>
</div>
