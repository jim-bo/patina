<script>
  // The viewer: an HTML toolbar (modes, tools, view toggles, undo) and an
  // HTML side panel (annotations and classes, or slides to compare) around
  // the Rust canvas. Every button runs a registry command through
  // window.patina, and greys out with the viewer's own reason when it
  // cannot run, as the desktop menus do.
  import { route, href, replaceView } from "../lib/router.svelte.js";
  import { api, thumbnail } from "../lib/api.js";
  import { viewer, startViewer, openSlide, run, reason, isOn } from "../lib/viewer.svelte.js";
  import DisplayPanel from "./DisplayPanel.svelte";

  let { projects } = $props();
  let canvas;
  let features = $state([]);
  let classes = $state([]);
  let slides = $state([]);
  let tab = $state("layers");
  // Open beside the slide on a laptop; on a phone it is a sheet that
  // starts closed, so the slide gets the screen.
  const narrow = () => matchMedia("(max-width: 720px)").matches;
  let panelOpen = $state(!narrow());
  // A one-time pointer to the closed panel, for people who have not found
  // their annotations and cell layers yet.
  const HINT = "patina.shell.layers-hint-seen";
  let hintSeen = $state(localStorage.getItem(HINT) === "1");
  function seen() {
    hintSeen = true;
    localStorage.setItem(HINT, "1");
  }
  function togglePanel() {
    panelOpen = !panelOpen;
    seen();
  }
  let notice = $state(null);
  let opening = $state(false);

  const MODES = [
    ["slide", "Slide"],
    ["compare", "Compare"],
    ["explore", "Explore"],
    ["review", "Review"],
  ];
  // Each tool's glyph stands alone when the window is narrow; the name is
  // always its accessible label and tooltip.
  const TOOLS = [
    ["move", "Move", "M", "✥"],
    ["rectangle", "Rectangle", "R", "▭"],
    ["ellipse", "Ellipse", "E", "○"],
    ["polygon", "Polygon", "P", "⬠"],
    ["brush", "Brush", "B", "✎"],
    ["points", "Points", ".", "⁘"],
  ];
  const TOGGLES = [
    ["view.overview", "Overview"],
    ["view.scale-bar", "Scale bar"],
  ];

  function say(e) {
    notice = String(e?.message || e);
    setTimeout(() => (notice = null), 4000);
  }
  const act = (id, args) => run(id, args).catch(say);

  // Start the wasm on first visit, then follow the address bar.
  $effect(() => {
    if (route.name !== "viewer" || !canvas) return;
    const { project, slide, view } = route;
    opening = true;
    startViewer(canvas)
      .then(() => openSlide(project, slide, view))
      .then(() => api(`/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/opened`, { method: "POST" }).catch(() => {}))
      .catch(say)
      .finally(() => (opening = false));
  });

  // The project's slides, for the Compare tab and the slide's name.
  $effect(() => {
    const p = route.project;
    if (!p) return;
    api(`/projects/${encodeURIComponent(p)}/slides`).then((s) => (slides = s)).catch(() => {});
  });
  // The project's name for the slide, else the file's own.
  const slideName = $derived(slides.find((s) => s.id === route.slide)?.name ?? viewer.page?.place?.slide_name ?? "");
  $effect(() => {
    const el = document.getElementById("crumb-slide");
    if (el) el.textContent = slideName || "Slide";
    document.title = slideName ? `${slideName} – Patina` : "Patina";
  });

  // Re-read annotations only when the viewer says they changed.
  const s = $derived(viewer.page?.slide);
  const changeKey = $derived(s ? `${s.annotations}|${s.undo}|${s.redo}|${s.selected?.join(",")}` : "");
  $effect(() => {
    changeKey;
    if (viewer.status !== "ready" || !s) {
      features = [];
      return;
    }
    run("objects.get").then((fc) => (features = fc.features || [])).catch(() => {});
    run("objects.classes").then((c) => (classes = c)).catch(() => {});
  });

  // The view in the address bar, for reload and shared links.
  $effect(() => {
    const v = viewer.page?.place?.view;
    if (v && route.name === "viewer" && !opening) replaceView(v);
  });

  const selected = $derived(new Set(s?.selected ?? []));
  const cells = $derived(s?.detections ?? 0);
  const layerCount = $derived(features.length + (cells ? 1 : 0));

  function centre(f) {
    const pts = [];
    const walk = (c) => (typeof c[0] === "number" ? pts.push(c) : c.forEach(walk));
    walk(f.geometry?.coordinates ?? []);
    if (!pts.length) return null;
    const xs = pts.map((p) => p[0]), ys = pts.map((p) => p[1]);
    return [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...ys) + Math.max(...ys)) / 2];
  }

  async function pick(f, e) {
    await act("objects.select", { ids: [f.id], toggle: e.shiftKey || e.metaKey || e.ctrlKey });
    const c = centre(f);
    if (c && !e.shiftKey) await act("view.set", { center: c });
  }

  const featureName = (f) => f.properties?.name || f.properties?.classification?.name || f.geometry?.type || "Annotation";
  const featureColor = (f) => {
    const c = f.properties?.classification?.color ?? f.properties?.color;
    return Array.isArray(c) ? `rgb(${c.join(",")})` : "#888";
  };
  const area = (f) => {
    const m = f.properties?.patina?.measurements ?? f.properties?.patina ?? {};
    const um = m.area_um2 ?? m["area_µm2"];
    if (um) return um >= 1e6 ? `${(um / 1e6).toFixed(2)} mm²` : `${Math.round(um).toLocaleString()} µm²`;
    return m.area_px ? `${Math.round(m.area_px).toLocaleString()} px²` : "";
  };
  const rgb = (c) => (Array.isArray(c) ? `rgb(${c.slice(0, 3).join(",")})` : "#888");
</script>

<div class={["viewer", { "panel-closed": !panelOpen }]}>
  <div class="toolbar" role="toolbar" aria-label="Viewer">
    <div class="seg modes" role="tablist" aria-label="Mode">
      {#each MODES as [id, label]}
        <button role="tab" aria-selected={viewer.page?.mode === id} onclick={() => act("view.mode", { mode: id })}>{label}</button>
      {/each}
    </div>

    <!-- Everything after the modes scrolls sideways rather than squeeze them. -->
    <div class="tools">
      <div class="seg" aria-label="Tools" role="group">
        {#each TOOLS as [id, label, key, glyph]}
          <button aria-pressed={s?.tool === id} aria-disabled={!!reason(`tools.${id}`)} aria-label={label} title={reason(`tools.${id}`) ?? `${label} (${key})`}
            onclick={() => !reason(`tools.${id}`) && act(`tools.${id}`)}><span class="glyph" aria-hidden="true">{glyph}</span><span class="label">{label}</span></button>
        {/each}
      </div>

      <div class="seg" role="group" aria-label="Zoom">
        <button aria-label="Zoom out" title="Zoom out (−)" onclick={() => act("view.zoom-out")}>−</button>
        <button title="Fit the slide (0)" onclick={() => act("view.fit")}>Fit</button>
        <button aria-label="Zoom in" title="Zoom in (+)" onclick={() => act("view.zoom-in")}>+</button>
      </div>

      <div class="seg" role="group" aria-label="History">
        <button aria-disabled={!s?.undo} aria-label="Undo" title={s?.undo ? `Undo ${s.undo}` : "Nothing to undo"} onclick={() => act("edit.undo")}><span class="glyph" aria-hidden="true">↶</span><span class="label">Undo</span></button>
        <button aria-disabled={!s?.redo} aria-label="Redo" title={s?.redo ? `Redo ${s.redo}` : "Nothing to redo"} onclick={() => act("edit.redo")}><span class="glyph" aria-hidden="true">↷</span><span class="label">Redo</span></button>
      </div>

      <div class="seg" role="group" aria-label="Show">
        {#each TOGGLES as [id, label]}
          <button aria-pressed={isOn(id)} aria-disabled={!!reason(id)} title={reason(id) ?? undefined} onclick={() => act(id)}>{label}</button>
        {/each}
      </div>
    </div>

  </div>

<div class="stage">
    <canvas bind:this={canvas} id="patina" aria-label="Slide viewer" tabindex="0"></canvas>
    {#if viewer.status === "loading"}
      <div class="loading" role="status">
        Loading the viewer… {(viewer.loaded / 1e6).toFixed(1)} MB
      </div>
    {:else if viewer.status === "failed"}
      <div class="loading error" role="alert">The viewer could not start: {viewer.error}</div>
    {:else if opening}
      <div class="loading subtle" role="status">Opening {slideName || "slide"}…</div>
    {/if}
    {#if notice}<div class="toast" role="status">{notice}</div>{/if}
    {#if !panelOpen && !hintSeen && viewer.status === "ready" && viewer.page?.mode === "slide"}
      <div class="hint" role="note">
        <p>Annotations, cell layers and classes are under <strong>Layers</strong>.</p>
        <div class="row">
          <button class="primary" onclick={() => { panelOpen = true; seen(); }}>Show layers</button>
          <button class="ghost" onclick={seen}>Got it</button>
        </div>
      </div>
    {/if}
  </div>

  {#if !panelOpen}
    <button class="strip" aria-controls="side" aria-expanded="false" onclick={togglePanel} title="Show the layers panel">
      <span>Layers</span><span class="badge">{layerCount}</span>
    </button>
  {/if}

  <aside id="side" class="side" hidden={!panelOpen} aria-label="Side panel">
    <div class="tabs" role="tablist">
      <button role="tab" aria-selected={tab === "layers"} onclick={() => (tab = "layers")}>Layers</button>
      <button role="tab" aria-selected={tab === "display"} onclick={() => (tab = "display")}>Display</button>
      <button role="tab" aria-selected={tab === "slides"} onclick={() => (tab = "slides")}>Slides</button>
      <button class="ghost close" aria-label="Hide the layers panel" title="Hide" onclick={togglePanel}>×</button>
    </div>

    {#if tab === "layers"}
      {#if cells}
        <section aria-labelledby="cells-h">
          <div class="layer-head">
            <h2 id="cells-h">Cells <span class="muted">{cells.toLocaleString()}</span></h2>
            <button class="small" aria-pressed={isOn("view.detections")} aria-disabled={!!reason("view.detections")}
              title={reason("view.detections") ?? "Show or hide the cells"} onclick={() => act("view.detections")}>
              {isOn("view.detections") ? "Shown" : "Hidden"}
            </button>
          </div>
        </section>
      {/if}

      <section aria-labelledby="ann-h">
        <div class="layer-head">
          <h2 id="ann-h">Annotations <span class="muted">{features.length}</span></h2>
          <button class="small" aria-pressed={isOn("view.annotations")} aria-disabled={!!reason("view.annotations")}
            title={reason("view.annotations") ?? "Show or hide the annotations"} onclick={() => act("view.annotations")}>
            {isOn("view.annotations") ? "Shown" : "Hidden"}
          </button>
        </div>
        {#if features.length === 0}
          <p class="muted">None yet. Pick a drawing tool above and draw on the slide.</p>
        {:else}
          <ul class="list" role="listbox" aria-multiselectable="true" aria-label="Annotations">
            {#each features as f (f.id)}
              <li role="option" aria-selected={selected.has(f.id)}>
                <button onclick={(e) => pick(f, e)}>
                  <span class="swatch" style:background={featureColor(f)}></span>
                  <span class="grow">{featureName(f)}</span>
                  <span class="muted small">{area(f)}</span>
                </button>
              </li>
            {/each}
          </ul>
          <div class="row">
            <button aria-disabled={!selected.size} onclick={() => selected.size && act("edit.delete")}>Delete selected</button>
            <button onclick={() => act("objects.select", { ids: [] })} aria-disabled={!selected.size}>Clear selection</button>
          </div>
        {/if}
      </section>

      <section aria-labelledby="cls-h">
        <h2 id="cls-h">Classes</h2>
        <p class="muted small">{selected.size ? `Click a class to set it on ${selected.size} selected.` : "Select annotations to classify them."}</p>
        <ul class="chips">
          {#each classes as c (c.name)}
            <li>
              <button aria-disabled={!selected.size} onclick={() => selected.size && act("objects.set-class", { class: c.name })}>
                <span class="swatch" style:background={rgb(c.color)}></span>{c.name}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {:else if tab === "display"}
      <DisplayPanel {act} slideKey={route.slide} />
    {:else}
      <section aria-labelledby="sl-h">
        <h2 id="sl-h">Slides in this project</h2>
        <ul class="slides">
          {#each slides as sl (sl.id)}
            <li class={{ current: sl.id === route.slide }}>
              <a href={href.slide(route.project, sl.id)}>
                <img src={thumbnail(route.project, sl.id)} alt="" loading="lazy" />
                <span class="grow">{sl.name}</span>
              </a>
              {#if sl.id !== route.slide}
                <button class="small" onclick={() => act("compare.open", { slide: sl.id })}>Compare</button>
              {/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  </aside>
</div>
