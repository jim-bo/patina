<script>
  // One patient: what can be compared with others, their scans and slides,
  // their samples, and everything the tables say in their own words.
  import { href } from "../lib/router.svelte.js";
  import { nameOf, images, linkTo } from "../lib/images.svelte.js";
  import { pts, loadPatient, filtering, many, studySaid } from "../lib/patients.svelte.js";
  import { measuredText, publishedText } from "../lib/numbers.js";
  import Picture from "../parts/Picture.svelte";
  import WideTable from "../parts/WideTable.svelte";
  let { project, id, study } = $props();
  let found = $state(null);
  let error = $state(null);
  $effect(() => {
    const [p, s, i] = [project, study, id];
    void pts.tables;
    error = null;
    loadPatient(p, s, i).then(
      (r) => { if (p === project && i === id && s === study) found = r; },
      (e) => { if (p === project && i === id && s === study) [found, error] = [null, e.status === 404 ? "This patient isn't in the project." : e.message]; },
    );
  });
  const one = $derived(found?.patient);
  const theirs = (keys) => [...images.scans, ...images.patients.flatMap((p) => p.slides)].filter((i) => keys.has(i.key));
  const scans = $derived(one ? theirs(new Set(one.scans ?? [])) : []);
  const slides = $derived(one ? theirs(new Set(one.slides.map(String))) : []);
  const sampleOf = (slide) => one.samples?.find((s) => s.slides.map(String).includes(slide.key))?.id;
  // Where they stand among the patients last listed.
  const at = $derived((pts.list ?? []).findIndex((p) => p.id === id && (p.study ?? "") === (study ?? "")));
  // What a table was measured on, if this patient has it.
  const onImage = (t) => t.image && [...scans, ...slides].find((i) => i.key === t.image);
  // What a table says, as read here; the rest of a rounded number is in its
  // tooltip.
  const text = (t, v) => (t.measured ? measuredText : publishedText)(v);
  const whole = (t, v) => (text(t, v) === v ? null : v);
  // The tables that say the patient was treated. The one shared field about
  // treatment is only about what came before surgery or sampling, so without
  // these its "No" would read as untreated.
  const treated = $derived((found?.published ?? []).filter((t) => t.treatments));
  let tables = $state({});
  function show(t) {
    const at = tables[found.published.indexOf(t)];
    at.open = true;
    at.scrollIntoView({ block: "start" });
    at.querySelector("summary").focus({ preventScroll: true });
  }
  const safe = (url) => (/^https?:\/\//.test(url ?? "") ? url : null);
</script>

{#snippet fact(v)}
  <div>
    <dt>{v.label}</dt>
    {#if v.value == null}<dd><em>{v.published}</em><small>As published; it can't be compared</small></dd>
    {:else}
      {@const shown = v.shown ?? v.value}
      <dd>{shown}{#if v.detail}<small>{v.detail}</small>{/if}{#if v.published.toLowerCase() !== shown.toLowerCase() && !shown.startsWith(`${v.published} `)}<small>Published as “{v.published}”</small>{/if}{#if v.field === "prior-treatment" && v.value === "no"}<small>Says nothing about later treatment</small>{/if}{#if v.differs?.length}<small class="differs">Another table says {v.differs.join(", ")}</small>{/if}</dd>
    {/if}
  </div>
{/snippet}
{#snippet treatments()}
  <div><dt>Treatments</dt><dd>{#each treated as t}<button class="link" onclick={() => show(t)}>Listed in {t.table}{t.sample ? `, sample ${t.sample}` : ""}</button>{/each}</dd></div>
{/snippet}
{#snippet tile(i, note)}
  <li><a class={["tile", i.kind]} href={linkTo(project, i)}><Picture image={i} /><span class="kind">{i.label}</span><span class="name">{nameOf(i)}{#if i.detail || note}<small>{[i.detail, note].filter(Boolean).join(" · ")}</small>{/if}</span></a></li>
{/snippet}

<nav class="bar" aria-label="Patients">
  <a class="button" href={href.tab(project, "patients")}>All patients</a>
  {#if at >= 0 && pts.list.length > 1}
    <span class="grow"></span>
    {#if at > 0}<a class="button" href={href.patient(project, pts.list[at - 1])}>Previous</a>{/if}
    <span class="muted">{at + 1} of {pts.found.toLocaleString("en")}{filtering() ? " that fit" : ""}</span>
    {#if at + 1 < pts.list.length}<a class="button" href={href.patient(project, pts.list[at + 1])}>Next</a>{/if}
  {/if}
</nav>

<h2 class="who">{one?.id ?? id}</h2>
{#if error}<p class="error" role="alert">{error}</p>
{:else if !one || one.id.toLowerCase() !== id.toLowerCase()}<p class="muted" role="status">Loading the patient…</p>
{:else}
  {#if one.namesakes?.length}
    <p class="same" role="note">This patient is from {studySaid(one.study)}. The project has another patient with this name, from {#each one.namesakes as s, i (s)}{i ? " and one from " : ""}<a href={href.patient(project, { id: one.id, study: s })}>{studySaid(s)}</a>{/each}. They may be the same person. Patina can't tell, so it counts each as a patient.</p>
  {/if}
  {@const last = one.values.some((v) => v.field === "prior-treatment") ? "prior-treatment" : one.values.at(-1)?.field}
  {#if one.values.length || treated.length}
    <dl>{#each one.values as v (v.field)}{@render fact(v)}{#if treated.length && v.field === last}{@render treatments()}{/if}{:else}{@render treatments()}{/each}</dl>
  {:else}<p class="muted">No table says anything about this patient that can be compared with others.</p>{/if}

  <div class="bar images"><h3>{[scans.length && many(scans.length, "scan"), slides.length && many(slides.length, "slide")].filter(Boolean).join(" and ") || "Images"}</h3>
    {#if scans.length && slides.length}<a class="button" href={href.beside(project, slides[0].id, scans[0].key)}>Open side by side</a>{/if}</div>
  {#if images.loading && !scans.length && !slides.length}<p class="muted" role="status">Loading images…</p>{/if}
  <ul class="grid">
    {#each scans as i (i.key)}{@render tile(i)}{/each}
    {#each slides as i (i.key)}{@render tile(i, sampleOf(i) && `Sample ${sampleOf(i)}`)}{/each}
  </ul>

  {#each (one.samples ?? []).filter((s) => s.values.length) as s (s.id)}
    <h3>Sample {s.id}</h3>
    <dl>{#each s.values as v (v.field)}{@render fact(v)}{/each}</dl>
  {/each}

  {#each [["Measured", found.published.filter((t) => t.measured)], ["As published", found.published.filter((t) => !t.measured)]] as [title, all] (title)}{#if all.length}
    <h3>{title}</h3>
    {#each all as t, k (k)}
      <details bind:this={tables[found.published.indexOf(t)]}>
        <summary>{t.table}{t.sample ? `, sample ${t.sample}` : ""} <small>{t.rows?.length ? many(t.rows.length, "row") : many(t.values.length, "value")}{t.changed ? ", counted before the cells changed" : ""}</small></summary>
        {#if t.changed}<p class="differs">The cells on this slide have changed since they were counted.</p>{/if}
        <table><tbody>{#each t.values as [column, value], n (n)}{@const on = column === t.image_column && onImage(t)}<tr><th scope="row">{column}</th>{#if on}<td><a href={linkTo(project, on)}>{nameOf(on)}</a></td>{:else}<td title={whole(t, value)}>{text(t, value)}</td>{/if}</tr>{/each}</tbody></table>
        {#if t.columns?.length}
          <WideTable label="{t.table}, row by row"><table><thead><tr>{#each t.columns as c (c)}<th scope="col">{c}</th>{/each}</tr></thead><tbody>{#each t.rows as r, n (n)}<tr>{#each r as v, i (i)}<td title={whole(t, v)}>{text(t, v)}</td>{/each}</tr>{/each}</tbody></table></WideTable>
        {:else if t.rows?.length}<p class="muted small">All {t.rows.length} rows say the same.</p>{/if}
        {#if t.measured}<p class="muted small">{t.origin.from}. For research, not for care.</p>{:else}{#each t.notes ?? [] as note, n (n)}<p class="muted small">{note}</p>{/each}<p class="muted small">{t.origin.licence || "Licence not stated"}{#if safe(t.origin.page)}{" · "}<a href={t.origin.page} target="_blank" rel="noopener">Source</a>{/if}{#if t.origin.citation}{" · "}Cite: {t.origin.citation}{/if}</p>{/if}
      </details>
    {/each}
  {/if}{/each}
{/if}

<style>
  .who { font-size: 22px; text-transform: none; letter-spacing: 0; color: var(--text); margin: 0 0 12px; overflow-wrap: anywhere; }
  .same { border-left: 3px solid #e9b35a; padding: 2px 0 2px 12px; margin: 0 0 14px; max-width: 80ch; overflow-wrap: anywhere; }
  h3 { font-size: 16px; margin: 24px 0 10px; } .images { margin: 24px 0 10px; } .images h3 { margin: 0; flex: 1; }
  dl { margin: 0; display: grid; gap: 1px; grid-template-columns: repeat(auto-fill, minmax(min(190px, 45%), 1fr)); background: var(--panel); border: 1px solid var(--line); border-radius: 12px; padding: 6px; }
  dl div { padding: 8px 10px; min-width: 0; } dt { color: var(--muted); font-size: 13px; } dd { margin: 0; overflow-wrap: anywhere; }
  small { display: block; color: var(--muted); font-size: 13px; } .differs { color: #e9b35a; }
  .link { display: block; background: none; border: 0; padding: 0; min-height: 24px; text-align: left; color: inherit; text-decoration: underline; font: inherit; cursor: pointer; overflow-wrap: anywhere; } details { scroll-margin-top: 80px; }
  .tile { position: relative; } .kind { position: absolute; left: 8px; top: 8px; background: #0d0f10d9; color: #fff; font: 650 12.5px/1 system-ui; padding: 5px 8px; border-radius: 6px; }
  details { border: 1px solid var(--line); border-radius: 10px; padding: 0 14px; margin-bottom: 8px; } summary { padding: 12px 0; cursor: pointer; overflow-wrap: anywhere; } summary small { display: inline; margin-left: 6px; }
  table { width: 100%; border-collapse: collapse; font-size: 14px; } th, td { text-align: left; vertical-align: top; font-weight: 400; padding: 5px 0; border-top: 1px solid #2a2d33; overflow-wrap: anywhere; } th { color: var(--muted); width: 45%; padding-right: 12px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { .button, .link { min-height: 44px; } .grid { grid-template-columns: 1fr 1fr; gap: 8px; } }
</style>
