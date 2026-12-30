<script>
  // Gating for a multiplex slide: a positivity threshold per marker, set on
  // its histogram (drag the line, or Otsu), and phenotypes built from the
  // gated markers (Cytotoxic T = CD3+ CD8+, parent T cell). The cells are
  // re-classified by the viewer on every change, as on the desktop.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { act, keys } from "../lib/shell.svelte.js";
  import { publicSite, viewOnly } from "../lib/session.svelte.js";

  const rev = $derived(keys.cells);
  const slideKey = $derived(keys.slide);

  let markers = $state([]); // multiplex.markers
  let gating = $state(null); // multiplex.gating
  $effect(() => {
    slideKey;
    rev;
    run("multiplex.markers").then((r) => (markers = (r.markers ?? []).filter((m) => !m.background))).catch(() => (markers = []));
  });
  // Gating needs each marker's intensity in each cell.
  const measured = $derived(markers.filter((m) => m.measurements?.length));
  // They come after the cells do.
  const coming = $derived(!!viewer.page?.slide?.measurements_pending);
  // A public site runs no analysis, in a person's own projects either.
  const canMeasure = $derived(!publicSite() && !viewOnly());
  let measuring = $state(false);
  async function measure() {
    measuring = true;
    await act("multiplex.measure", { compartments: ["nucleus", "cell"], stats: ["mean"] });
    measuring = false;
  }
  $effect(() => {
    rev;
    run("multiplex.gating").then((g) => (gating = g)).catch(() => (gating = null));
  });
  const gate = (marker) => gating?.markers?.find((g) => g.marker === marker);
  const phenotypes = $derived(gating?.phenotypes ?? []);
  const gated = $derived((gating?.markers ?? []).map((g) => g.marker));

  // ---- the open marker's histogram ----
  let open = $state(null);
  let hist = $state(null);
  let dragging = $state(null); // threshold while the line is dragged
  $effect(() => {
    rev;
    const m = open;
    hist = null;
    if (!m) return;
    run("multiplex.histogram", { marker: m, bins: 64 }).then((h) => (hist = h)).catch(() => (hist = null));
  });

  const W = 268, H = 84;
  // The bins' edges may be spaced evenly on a log scale: place values by
  // their bin, so the plot and the line agree whatever the spacing.
  function xOf(v) {
    const e = hist?.edges;
    if (!e?.length) return 0;
    if (v <= e[0]) return 0;
    if (v >= e[e.length - 1]) return W;
    let i = 1;
    while (e[i] < v) i++;
    const f = (v - e[i - 1]) / (e[i] - e[i - 1]);
    return ((i - 1 + f) / (e.length - 1)) * W;
  }
  function valueOf(x) {
    const e = hist.edges;
    const t = Math.max(0, Math.min(1, x / W)) * (e.length - 1);
    const i = Math.min(Math.floor(t), e.length - 2);
    return e[i] + (t - i) * (e[i + 1] - e[i]);
  }
  const bars = $derived.by(() => {
    if (!hist) return [];
    // Square-root heights keep the small positive hump visible beside a
    // tall negative peak.
    const top = Math.sqrt(Math.max(1, ...hist.counts));
    const w = W / hist.counts.length;
    return hist.counts.map((n, i) => ({ x: i * w, w: Math.max(1, w - 1), h: (Math.sqrt(n) / top) * (H - 4) }));
  });
  const line = $derived(dragging ?? gate(open)?.threshold ?? null);

  function toValue(e) {
    const r = e.currentTarget.getBoundingClientRect();
    return valueOf(((e.clientX - r.left) / r.width) * W);
  }
  function down(e) {
    if (!hist) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    // A finger may be on its way past, to scroll.
    finger = e.pointerType === "touch" ? e.clientX : null;
    if (finger === null) dragging = toValue(e);
  }
  let finger = null;
  function move(e) {
    if (finger !== null && Math.abs(e.clientX - finger) > 8) finger = null;
    else if (finger !== null || dragging == null) return;
    dragging = toValue(e);
  }
  const cancel = () => (finger = dragging = null);
  async function up(e) {
    if (finger !== null) dragging = toValue(e);
    finger = null;
    if (dragging == null) return;
    const t = dragging;
    await act("multiplex.set-gate", { marker: open, threshold: t });
    dragging = null;
  }
  function key(e) {
    if (!hist || !["ArrowLeft", "ArrowRight"].includes(e.key)) return;
    e.preventDefault();
    const cur = line ?? hist.otsu;
    const step = (e.key === "ArrowRight" ? 1 : -1) * (e.shiftKey ? 5 : 1);
    act("multiplex.set-gate", { marker: open, threshold: valueOf(xOf(cur) + (step * W) / 100) });
  }
  const num = (x) => (x == null ? "" : Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
  const pct = (f) => `${(100 * f).toFixed(1)}%`;

  // ---- phenotypes ----
  let adding = $state(false);
  let pName = $state("");
  let pPos = $state([]);
  let pNeg = $state([]);
  let pParent = $state("");
  function cycle(m) {
    // Off -> positive -> negative -> off.
    if (pPos.includes(m)) {
      pPos = pPos.filter((x) => x !== m);
      pNeg = [...pNeg, m];
    } else if (pNeg.includes(m)) pNeg = pNeg.filter((x) => x !== m);
    else pPos = [...pPos, m];
  }
  async function addPhenotype() {
    if (!pName.trim() || !(pPos.length + pNeg.length)) return;
    const args = { name: pName.trim(), positive: pPos, negative: pNeg };
    if (pParent) args.parent = pParent;
    const r = await act("multiplex.set-phenotype", args);
    if (r) {
      adding = false;
      pName = "";
      pPos = [];
      pNeg = [];
      pParent = "";
    }
  }
  const rule = (p) => [...p.positive.map((m) => `${m}+`), ...p.negative.map((m) => `${m}−`)].join(" ");
  const rgb = (c) => (Array.isArray(c) ? `rgb(${c.slice(0, 3).join(",")})` : "#888");
  const count = (name) => gating?.classes?.[name] ?? 0;
</script>

<section aria-labelledby="gate-h">
  <h3 id="gate-h">Markers</h3>
  <p class="facts">Set where each marker turns positive. Cells are re-classified as you go.</p>
  {#if markers.length && !measured.length}
    {#if coming}
      <p class="facts" role="status">Loading each cell's marker intensities…</p>
    {:else}
      <p class="facts">The cells have no marker intensities{canMeasure ? " yet" : ", so there is nothing to gate"}.</p>
      {#if canMeasure}<button class="solid" aria-disabled={measuring} onclick={() => !measuring && measure()}>{measuring ? "Measuring…" : "Measure the markers"}</button>{/if}
    {/if}
  {/if}
  <ul class="markers">
    {#each measured as m (m.marker)}
      <li class={{ open: open === m.marker }}>
        <button class="marker" aria-expanded={open === m.marker} onclick={() => (open = open === m.marker ? null : m.marker)}>
          <span class="grow">{m.marker}</span>
          {#if gate(m.marker)}
            <small>{pct(gate(m.marker).fraction)} positive</small>
          {:else}
            <small>not gated</small>
          {/if}
        </button>
        {#if open === m.marker}
          <div class="gate">
            <svg viewBox={`0 0 ${W} ${H}`} class="hist" role="slider" tabindex="0"
              aria-label={`${m.marker} threshold`} aria-valuenow={line ?? undefined} aria-valuetext={line == null ? "not set" : num(line)}
              onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={cancel} onkeydown={key}>
              {#each bars as b}<rect x={b.x} y={H - b.h} width={b.w} height={b.h} class={{ pos: line != null && b.x >= xOf(line) }} />{/each}
              {#if hist}
                <line x1={xOf(hist.otsu)} x2={xOf(hist.otsu)} y1="0" y2={H} class="otsu" />
              {/if}
              {#if line != null && hist}
                <line x1={xOf(line)} x2={xOf(line)} y1="0" y2={H} class="thr" />
              {/if}
            </svg>
            <div class="axis muted small"><span>{num(hist?.edges?.[0])}</span><span>{hist?.measurement ?? m.default_measurement}</span><span>{num(hist?.edges?.at(-1))}</span></div>
            <div class="line wrap">
              <label class="inline">Threshold
                <input type="number" step="any" value={line == null ? "" : Number(line.toFixed(2))} aria-label={`${m.marker} threshold value`}
                  onchange={(e) => e.currentTarget.value !== "" && act("multiplex.set-gate", { marker: m.marker, threshold: Number(e.currentTarget.value) })} />
              </label>
            </div>
            <div class="line wrap">
              <button class="quiet" title="Otsu's threshold on the log of the values" onclick={() => act("multiplex.set-gate", { marker: m.marker, auto: "otsu-log" })}>Auto</button>
              <button class="quiet" title="Otsu's threshold on the values" onclick={() => act("multiplex.set-gate", { marker: m.marker, auto: "otsu" })}>Otsu</button>
              {#if gate(m.marker)}
                <button class="quiet" onclick={() => act("multiplex.remove-gate", { marker: m.marker })}>Remove gate</button>
              {/if}
            </div>
            {#if gate(m.marker)}
              <p class="facts">{gate(m.marker).positive.toLocaleString()} of {gate(m.marker).cells.toLocaleString()} cells at or above {num(gate(m.marker).threshold)}.</p>
            {/if}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
</section>

<section aria-labelledby="pheno-h">
  <div class="sechead">
    <h3 id="pheno-h">Phenotypes</h3>
    {#if gated.length && !adding}
      <button class="quiet" onclick={() => (adding = true)}>Add</button>
    {/if}
  </div>
  {#if !gated.length}
    <p class="facts">Gate a marker first, then build phenotypes from the gated markers.</p>
  {:else if !phenotypes.length && !adding}
    <p class="facts">No phenotypes yet: cells are named by their positive markers.</p>
  {/if}
  <ul class="list phenos">
    {#each phenotypes as p (p.name)}
      <li>
        <span class="swatch" style:background={rgb(p.color)}></span>
        <span class="grow"><span>{p.name}</span> <span class="facts">{rule(p)}{p.parent ? ` · in ${p.parent}` : ""}</span></span>
        <span class="n">{count(p.name).toLocaleString()}</span>
        <button class="icon" aria-label={`Remove ${p.name}`} title="Remove" onclick={() => act("multiplex.remove-phenotype", { name: p.name })}>×</button>
      </li>
    {/each}
  </ul>
  {#if adding}
    <form class="add-pheno" onsubmit={(e) => { e.preventDefault(); addPhenotype(); }}>
      <label>Name <input bind:value={pName} placeholder="Cytotoxic T" required /></label>
      <p class="facts">Tap a marker: once for positive, twice for negative.</p>
      <ul class="chips">
        {#each gated as m}
          <li><button type="button" aria-pressed={pPos.includes(m) || pNeg.includes(m)} onclick={() => cycle(m)}>
            {m}{pPos.includes(m) ? "+" : pNeg.includes(m) ? "−" : ""}</button></li>
        {/each}
      </ul>
      {#if phenotypes.length}
        <label>Inside
          <select bind:value={pParent}>
            <option value="">Any cell</option>
            {#each phenotypes as p (p.name)}<option value={p.name}>{p.name}</option>{/each}
          </select>
        </label>
      {/if}
      <div class="line wrap">
        <button class="solid" type="submit" aria-disabled={!pName.trim() || !(pPos.length + pNeg.length)}>Add phenotype</button>
        <button type="button" class="quiet" onclick={() => (adding = false)}>Cancel</button>
      </div>
    </form>
  {/if}
  {#if gating?.overrides}
    <p class="facts">{gating.overrides.toLocaleString()} cells keep a class set by hand.</p>
  {/if}
</section>
