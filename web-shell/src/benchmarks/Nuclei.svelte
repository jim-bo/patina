<script>
  // Finding nuclei: a row for each organ, and more about the one chosen.
  import { route, href, readdress } from "../lib/router.svelte.js";
  import { results, METHODS, range } from "./data.js";
  import Outlined from "./Outlined.svelte";
  let { task } = $props();

  const ids = Object.keys(METHODS);
  const organs = results.organs.filter((o) => results.nuclei[o.id]).map((o) => ({ ...o, ...results.nuclei[o.id] }));
  const scored = organs.filter((o) => o.state === "ok");
  const word = { ok: "", early: " (small sample)", few: " (too few)" };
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

  const LEARNED = {
    no: "It had not seen these images.",
    unknown: "It may have learned from some of these patients, which would flatter it.",
    "same patients possible": "It may have learned from some of these patients, which would flatter it.",
    yes: "It learned from images of this set, which flatters it.",
    "threshold chosen on 10 of its images": "Its settings were chosen on 10 of these images, so this may flatter it.",
  };
  const people = results.people;
  const pictured = (id) => ["breast", "skin"].includes(id);
</script>

<div class="two nuclei">
  <div class="pick">
    <label class="tissue">Your tissue
      <select value={o.id} onchange={(e) => choose(e.target.value)}>
        {#each organs as x (x.id)}<option value={x.id}>{x.name}{word[x.state]}</option>{/each}
      </select>
    </label>
  </div>

  <section class="all">
    <h2>{task.chart}</h2>
    <p class="key">{#each ids as id (id)}<span><svg width="14" height="14" viewBox="-7 -7 14 14" aria-hidden="true"><path d={METHODS[id].shape} fill={METHODS[id].colour} /></svg>{METHODS[id].name}</span>{/each}</p>
    <div class="chart">
      {#each scored as r (r.id)}
        <button class="line" aria-pressed={r.id === o.id} onclick={() => look(r.id)} aria-label="{r.name}: {ids.map((id) => `${METHODS[id].name} ${r.methods[id].f1.toFixed(2)}`).join(', ')}">
          <span><strong>{r.name}</strong><small class="muted">{r.set}, {r.count}</small></span>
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
      <div class="line scale" aria-hidden="true"><span></span><span class="track">{#each TICKS as t (t)}<span style:left={x(t)}>{t.toFixed(1)}</span>{/each}</span></div>
    </div>
    <p class="muted small">{task.axis}</p>
    <label class="check"><input type="checkbox" bind:checked={originals}><span>Show the authors’ own programs as rings, to check that Patina’s versions are faithful</span></label>
  </section>

  <section class="one" aria-live="polite" bind:this={details}>
    <h2>{o.name}{#if o.about}<small class="muted">{o.about}</small>{/if}</h2>
    {#if o.state === "few"}
      <div class="box gap"><strong>Only {o.count} so far, too few for a score</strong><p>Good results on another organ don’t carry over.</p></div>
    {:else}
      {#if o.state === "early"}
        <div class="box gap"><strong>Small sample: {range(ids.map((id) => o.methods[id].f1))} on {o.count} from {o.set}</strong><p>Too few to rely on. {o.set === "PanNuke" ? "The set names no patients, and KongNet and Cellpose-SAM learned from other images of it." : ""}</p></div>
      {/if}
      {#if o.state === "ok"}<p class="muted small">{o.set}, {o.count}. Compare it only with other organs from {o.set}: other people marked the rest.</p>{/if}
      <ul class="found">
        {#each ids as id (id)}
          {@const m = o.methods[id]}
          <li><svg width="16" height="16" viewBox="-8 -8 16 16" aria-hidden="true"><path d={METHODS[id].shape} fill={METHODS[id].colour} /></svg>
            <span><strong>{METHODS[id].name}</strong> found {Math.round(m.found * 100)} of every 100 nuclei. {Math.round(m.right * 100)} of every 100 it outlined were right.<small class="muted">{LEARNED[m.seen] ?? ""}</small></span></li>
        {/each}
      </ul>
      {#if o.kinds?.length}
        <p>By cancer type: {#each o.kinds as k, i (k.name)}{i ? "; " : ""}{k.name.toLowerCase()} {k.text} ({k.count}{k.state === "early" ? ", small sample" : ""}){/each}.</p>
      {/if}
      {#if o.methods[ids[0]].worst != null}<p>Expect some bad fields: on the worst tenth of these images, scores fell to {range(ids.map((id) => o.methods[id].worst))}.</p>{/if}
      {#if o.others?.length}
        <p>On other images, marked by other people: {#each o.others as k, i (k.name)}{i ? "; " : ""}{k.text} on {k.name} ({k.count}, found {k.found}){/each}. Don’t compare these with the scores above.</p>
      {/if}
      {#if o.id === "breast"}<p>How well do people agree? Six pathologists, compared with each other on up to {people.images} images of NuCLS, scored {people.mean}. The closest two reached {people.high}, and the furthest apart {people.low}.</p>{/if}
      {#if pictured(o.id)}
        <h3>See it on {o.id === "breast" ? "NuCLS" : "PUMA"} images</h3>
        <Outlined organ={o.id} />
      {:else}
        <div class="box gap"><p>{#if o.set === "OCELOT"}These images come from <a href="https://zenodo.org/records/8417503" target="_blank" rel="noopener">OCELOT</a>, which allows research use only, so they aren’t shown here.{" "}{/if}Breast and skin have pictures.</p>
          <p class="chips"><button onclick={() => choose("breast")}>Breast</button><button onclick={() => choose("skin")}>Skin</button></p></div>
      {/if}
    {/if}
  </section>
</div>
