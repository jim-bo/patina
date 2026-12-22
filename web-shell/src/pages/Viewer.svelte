<script>
  // The viewer: Patina's Rust canvas fills the window, and the HTML around
  // it floats on top. Five tasks (Look, Annotate, Cells, Compare, Review)
  // decide what the one card on the left holds; the selected annotation's
  // details float on the right; the project's slides run along the bottom;
  // overview and zoom sit bottom right; "Find anything" (Ctrl/Cmd+K) top
  // right stands in for menus. On a phone the tasks sit along the bottom,
  // each opening a sheet over the lower part of the slide.
  //
  // Everything that changes the slide runs a registry command through
  // window.patina, so agents, the desktop app and this page share one set
  // of actions. Panel contents live in ../parts and don't know where they
  // are placed.
  import { untrack } from "svelte";
  import { route, href, replaceView, classicViewer, catalogPage } from "../lib/router.svelte.js";
  import { api } from "../lib/api.js";
  import { session, signOut, displayName, viewOnly } from "../lib/session.svelte.js";
  import { viewer, startViewer, openSlide, openSeries, run, reason, isOn } from "../lib/viewer.svelte.js";
  import { ui, act, say, tasks, TITLE, setTask, selectedFeature, hasCells, multichannel } from "../lib/shell.svelte.js";
  import { usage, countsUsage, startUsage, closeNotice } from "../lib/usage.svelte.js";
  import Icon from "../parts/Icon.svelte";
  import Eye from "../parts/Eye.svelte";
  import Tools from "../parts/Tools.svelte";
  import History from "../parts/History.svelte";
  import Zoom from "../parts/Zoom.svelte";
  import Overview from "../parts/Overview.svelte";
  import Annotations from "../parts/Annotations.svelte";
  import CellTypes from "../parts/CellTypes.svelte";
  import Channels from "../parts/Channels.svelte";
  import Details from "../parts/Details.svelte";
  import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte";
  import Explore from "../parts/Explore.svelte";
  import Gating from "../parts/Gating.svelte";
  import CellTable from "../parts/CellTable.svelte";
  import Classify from "../parts/Classify.svelte";
  import Review from "../parts/Review.svelte";
  import Detect from "../parts/Detect.svelte";
  import Palette from "../parts/Palette.svelte";
  import SeriesBar from "../parts/SeriesBar.svelte";

  let { projects } = $props();
  let canvas, root;
  let stage = $state({ w: 0, h: 0 });
  let opening = $state(false);
  let acctOpen = $state(false);
  // The slide name opens a menu: the way out, and the project's other slides.
  let slideMenu = $state(false);
  let open = $state({ ann: true, cells: true, image: true });

  // A radiology series (CT, MR, PET) in the slice viewer, rather than a slide.
  const seriesMode = $derived(!!(route.study || route.radiology));

  // Start the wasm on first visit, then follow the address bar.
  $effect(() => {
    if (route.name !== "viewer" || !canvas) return;
    const { project, slide, view, study, series, radiology, slice, window: wl } = route;
    opening = true;
    if (study || radiology) {
      // The view-only site keeps the slice headers of the IDC series it
      // links to, so the first slice shows without reading every file.
      const uuid = radiology?.startsWith("idc:") ? radiology.slice(4) : null;
      const index = uuid && viewOnly() ? `/radiology/${uuid}.json` : undefined;
      startViewer(canvas)
        .then(() => openSeries({ project, study, series, source: radiology, index, slice, window: wl }))
        .catch(say)
        .finally(() => (opening = false));
      return;
    }
    startViewer(canvas)
      .then(() => openSlide(project, slide, view))
      .then(() => api(`/projects/${encodeURIComponent(project)}/slides/${encodeURIComponent(slide)}/opened`, { method: "POST" }).catch(() => {}))
      .catch(say)
      .finally(() => (opening = false));
  });

  // A catalog slide whose close-ups are not stored, in a month whose budget
  // for preparing them is spent: say why zooming in stays blurred.
  let paused = $state(null);
  $effect(() => {
    const slide = catalogPage(route.project) && route.slide;
    paused = null;
    if (!slide) return;
    api(`/images/${slide}/ready`)
      .then((r) => { if (route.slide === slide && r.paused && !r.full) paused = r; })
      .catch(() => {});
  });

  // On a site that counts usage (patina.bio): where people look.
  let counting = false;
  $effect(() => {
    if (counting || viewer.status !== "ready") return;
    counting = true;
    startUsage(root);
  });

  // The project's slides, for the strip, Compare and the slide's name.
  $effect(() => {
    const p = route.project;
    if (!p) return;
    api(`/projects/${encodeURIComponent(p)}/slides`).then((s) => (ui.slides = s)).catch(() => {});
  });
  const project = $derived(projects.find((p) => p.id === route.project));
  // The way out: back to the project's slides (where Home and, on the
  // view-only site, the front page are one more step away).
  const backTo = $derived(route.project ? href.project(route.project) : href.home());
  const backLabel = $derived(route.project ? `Back to ${project?.name ?? "the project"}` : "Back to Home");
  const seriesName = $derived(viewer.page?.series?.series?.[viewer.page?.series?.current] ?? "");
  const slideName = $derived(seriesMode ? seriesName : (ui.slides.find((s) => s.id === route.slide)?.name ?? viewer.page?.place?.slide_name ?? ""));
  $effect(() => {
    document.title = slideName ? `${slideName} – Patina` : "Patina";
  });

  // Re-read annotations and classes only when the viewer says they changed.
  const s = $derived(viewer.page?.slide);
  const annKey = $derived(s ? `${route.slide}|${s.annotations}|${s.undo}|${s.redo}|${s.selected?.join(",")}` : "");
  // (Each effect below depends on its key alone: page() is a new object on
  // every change, so reading it directly would re-run them as you pan.)
  $effect(() => {
    if (!annKey || viewer.status !== "ready") {
      ui.features = [];
      return;
    }
    run("objects.get").then((fc) => (ui.features = fc.features || [])).catch(() => {});
    run("objects.classes").then((c) => (ui.classes = c)).catch(() => {});
  });
  // The cells' summary (classes, colours, measurements) when they change.
  const cellKey = $derived(s ? `${route.slide}|${s.detections}|${s.cells_rev}` : "");
  $effect(() => {
    if (!cellKey || !untrack(() => s?.detections)) {
      ui.summary = null;
      return;
    }
    // Measurements may still be on their way when the cells arrive: try
    // again a few times.
    let tries = 0, gone = false;
    const read = () =>
      run("detections.summary")
        .then((r) => !gone && (ui.summary = r))
        .catch((e) => {
          if (gone) return;
          if (++tries < 30) setTimeout(read, 1000);
          else console.warn("Patina: could not read the cells", e);
        });
    read();
    return () => (gone = true);
  });
  // Gating is for slides with markers.
  let markers = $state(false);
  const markerKey = $derived(`${route.slide}|${(s?.detections ?? 0) > 0}|${multichannel()}`);
  $effect(() => {
    markerKey;
    markers = false;
    if (!untrack(() => s?.detections && multichannel())) return;
    run("multiplex.markers").then((r) => (markers = (r.markers ?? []).length > 0)).catch(() => {});
  });

  // The view in the address bar, for reload and shared links.
  $effect(() => {
    const v = viewer.page?.place?.view;
    if (v && route.name === "viewer" && !opening) replaceView(v);
  });

  // Which task the viewer is in: the tabs, and Compare whenever the viewer
  // shows a second pane.
  const now = $derived(viewer.page?.mode === "compare" ? "compare" : ui.task);
  const tool = $derived(s?.tool ?? "move");
  const drawing = $derived(tool !== "move");
  const sel = $derived(selectedFeature());
  const details = $derived(!!sel && now !== "compare");

  // Tell the canvas which part of it the floating cards cover, so fit and
  // zoom-to-annotation centre in the part you can see.
  const pad = $derived(
    seriesMode
      ? (ui.phone ? { left: 0, right: 0, top: 64, bottom: 116 } : { left: 0, right: 0, top: stage.w < 1100 ? 150 : 104, bottom: 0 })
      : ui.phone
      ? { left: 0, right: 0, top: 60, bottom: ui.sheet ? stage.h * 0.47 : 74 }
      : { left: ui.card ? 312 : 0, right: details ? 312 : 0, top: now === "annotate" ? 118 : 64, bottom: ui.film ? 80 : 60 },
  );
  $effect(() => {
    const p = { ...pad };
    if (viewer.status === "ready") run("view.insets", p).catch(() => {});
  });

  function key(e) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      e.stopPropagation();
      ui.palette = !ui.palette;
    }
  }
  const closeAcct = (e) => {
    if (!e.target.closest?.(".acct")) acctOpen = false;
    if (!e.target.closest?.(".where, .slidemenu")) slideMenu = false;
  };

  const sections = $derived([
    ["ann", "Annotations", `${ui.features.length}`, "view.annotations"],
    ...(hasCells() ? [["cells", "Cells", (s?.detections ?? 0).toLocaleString(), "view.detections"]] : []),
    ["image", multichannel() ? "Channels" : "Colour", multichannel() ? `${(s?.display?.channels ?? []).filter((c) => c.visible).length} of ${(s?.display?.channels ?? []).length}${s?.display?.loading ? " · loading…" : ""}` : "", null],
  ]);
  // Compare: every slide on the canvas has its own controls.
  let folded = $state({});
  const sides = $derived.by(() => {
    const others = viewer.page?.panes ?? [];
    const main = { pane: 0, place: viewer.page?.main_place, name: viewer.page?.place?.slide_name, display: s?.display };
    return (s ? [main, ...others] : []).map((p) => {
      const ch = p.display?.channels ?? [];
      const what = ch.length ? "Channels" : "Colour";
      return {
        pane: p.pane,
        title: others.length ? `${p.place}: ${what.toLowerCase()}` : what,
        name: others.length ? p.name : "",
        count: ch.length ? `${ch.filter((c) => c.visible).length} of ${ch.length}${p.display.loading ? " · loading…" : ""}` : "",
      };
    });
  });
  const drawClass = $derived(s?.draw_class ?? null);
  const toolName = $derived({ rectangle: "Rectangle", ellipse: "Ellipse", polygon: "Polygon", brush: "Brush", points: "Points", line: "Line", polyline: "Polyline", wand: "Wand" }[tool] ?? tool);
</script>

<svelte:window onkeydowncapture={key} onclick={closeAcct} />

{#snippet body()}
  {#if now === "look"}
    {#each sections as [id, name, count, toggle] (id)}
      <div class="sec">
        <div class="sechead">
          <button class="fold" aria-expanded={open[id]} onclick={() => (open[id] = !open[id])}><Icon name={open[id] ? "down" : "right"} size={14} />{name}<small>{count}</small></button>
          {#if toggle}<Eye on={isOn(toggle)} label={name.toLowerCase()} flip={() => act(toggle)} />{/if}
        </div>
        {#if open[id]}{#if id === "ann"}<Annotations done={() => ui.phone && (ui.sheet = false)} />{:else if id === "cells"}<CellTypes />{:else}<Channels />{/if}{/if}
      </div>
    {/each}
  {:else}
    <div class="pad">
      {#if now === "annotate"}
        {#if ui.phone}<Tools labels skipMove />{/if}
        <h3>New shapes are labelled</h3>
        <div class="chips" role="group" aria-label="Class for new shapes">
          <button aria-pressed={!drawClass} onclick={() => act("tools.class", { class: "" })}>No class</button>
          {#each ui.classes as c (c.name)}<button aria-pressed={drawClass === c.name} onclick={() => act("tools.class", { class: c.name })}><i class="dot" style:background={`rgb(${c.color.slice(0, 3).join(",")})`}></i>{c.name}</button>{/each}
        </div>
        <div class="sechead drawn"><h3>Drawn so far <small>{ui.features.length}</small></h3>{#if ui.phone}<History />{/if}<Eye on={isOn("view.annotations")} label="annotations" flip={() => act("view.annotations")} /></div>
        <Annotations done={() => ui.phone && (ui.sheet = false)} />
      {:else if now === "cells"}
        {#if hasCells()}
          <CellTypes />
          {#if markers}<Gating />{/if}
          <h3>Plot two measurements</h3>
          <Explore />
          <CellTable />
          <Classify />
          {#if !viewOnly()}
            <h3>Find more cells</h3>
            <Detect {stage} />
          {/if}
        {:else if viewOnly()}
          <p class="empty">No cells on this slide.</p>
        {:else}
          <p class="empty">No cells on this slide yet. Find them with a cell detector:</p>
          <Detect {stage} />
        {/if}
      {:else if now === "compare"}
        <Compare />
        {#each sides as p (p.pane)}
          <div class="sec side">
            <button class="fold" aria-expanded={!folded[p.pane]} onclick={() => (folded[p.pane] = !folded[p.pane])}><Icon name={folded[p.pane] ? "right" : "down"} size={14} />{p.title}<small>{p.count}</small></button>
            {#if p.name}<p class="facts of">{p.name}</p>{/if}
            {#if !folded[p.pane]}<Channels pane={p.pane} views={false} />{/if}
          </div>
        {/each}
      {:else}
        <Review />
      {/if}
    </div>
  {/if}
{/snippet}

<div class="vw" bind:this={root}>
  <div class={["app", "canvas", "both", { phone: ui.phone }]}>
    <div class="stage" bind:clientWidth={stage.w} bind:clientHeight={stage.h}>
      <canvas bind:this={canvas} id="patina" aria-label="Slide viewer" tabindex="0"></canvas>
    </div>
    {#if viewer.status === "loading"}
      <div class="loading" role="status">Loading the viewer… {(viewer.loaded / 1e6).toFixed(1)} MB</div>
    {:else if viewer.status === "failed"}
      <div class="loading error" role="alert">The viewer could not start: {viewer.error}</div>
    {:else if opening}
      <div class="busy" role="status">Opening {slideName || (seriesMode ? "study" : "slide")}…</div>
    {/if}
    {#if ui.notice}<div class="toast" role="status">{ui.notice}</div>{/if}
    {#if paused && !seriesMode && !opening}
      <section class="float usage" aria-label="Close-ups paused">
        <p>{paused.overview ? "This slide shows its zoomed-out view only." : "This slide cannot be prepared right now."} This month's budget for preparing close-ups is spent; they are back on {new Date(paused.until).toLocaleDateString(undefined, { day: "numeric", month: "long", timeZone: "UTC" })}.</p>
        <button onclick={() => (paused = null)}>OK</button>
      </section>
    {:else if usage.notice && !seriesMode && !opening && !(ui.phone && ui.sheet)}
      <section class="float usage" aria-label="Privacy notice">
        <p>We count which areas of slides people look at, so those can load faster. We don't record who you are. <a href="/privacy/">Privacy and how to turn it off</a></p>
        <button onclick={closeNotice}>OK</button>
      </section>
    {/if}

    <header class="float where">
      <a class="back" href={backTo} title={backLabel} aria-label={backLabel}><Icon name="left" size={20} /></a>
      <button class="slidename" aria-haspopup="menu" aria-expanded={slideMenu} title="Other slides, and the way out" onclick={() => (slideMenu = !slideMenu)}>
        <span><small>{project?.name ?? (seriesMode ? "Radiology" : "Project")}</small><strong>{slideName || (seriesMode ? "Study" : "Slide")}</strong></span><Icon name={slideMenu ? "up" : "down"} size={16} />
      </button>
    </header>
    <div class="float actions">
      <button class="find" aria-label="Find anything" title="Find anything (Ctrl+K)" onclick={() => (ui.palette = true)}><Icon name="search" />{#if !ui.phone}<span>Find anything</span><kbd>⌘K</kbd>{/if}</button>
      {#if session.me || viewOnly()}
        <div class="acct">
          {#if session.me}
            <button aria-haspopup="menu" aria-expanded={acctOpen} aria-label="Account: {displayName()}" title={displayName()} onclick={() => (acctOpen = !acctOpen)}><span class="avatar" aria-hidden="true">{displayName().slice(0, 1).toUpperCase()}</span></button>
          {:else}
            <button aria-haspopup="menu" aria-expanded={acctOpen} aria-label="Menu" title="Menu" onclick={() => (acctOpen = !acctOpen)}><Icon name="menu" /></button>
          {/if}
          {#if acctOpen}
            <ul class="menu" role="menu">
              <li role="none"><a role="menuitem" href={href.home()}>{viewOnly() ? "All examples" : "Home"}</a></li>
              {#if catalogPage(route.project)}<li role="none"><a role="menuitem" href={href.catalog()}>Data catalog</a></li>{/if}
              {#if route.project}<li role="none"><a role="menuitem" href={href.project(route.project)}>All slides in {project?.name ?? "the project"}</a></li>{/if}
              <li role="none"><a role="menuitem" href={classicViewer()}>Classic web viewer</a></li>
              {#if session.me}<li role="none"><button role="menuitem" onclick={signOut}>Sign out {displayName()}</button></li>{/if}
              {#if viewOnly()}<li role="none"><a role="menuitem" href="/">About Patina</a></li>{/if}
              {#if countsUsage}
                <li role="none"><a role="menuitem" href="/privacy/">Privacy</a></li>
                <li role="none"><a role="menuitem" href="/terms/">Terms of use</a></li>
              {/if}
            </ul>
          {/if}
        </div>
      {/if}
    </div>

    {#if seriesMode}
      <SeriesBar />
    {:else}
    {#if slideMenu}
      <div class="float slidemenu" aria-label="Slides and places">
        <nav class="out" aria-label="Go to">
          {#if viewOnly()}<a href="/"><Icon name="left" size={16} />Patina's front page</a><a href={href.home()}>All examples</a>
          {:else}<a href={href.home()}><Icon name="left" size={16} />Home</a>{/if}
          {#if route.project}<a href={href.project(route.project)}>All slides in {project?.name ?? "the project"}</a>{/if}
        </nav>
        <h3>Slides in this project</h3>
        <Slides compare done={() => (slideMenu = false)} />
      </div>
    {/if}
    {#if !ui.phone}
      <nav class="float modes tasktabs" aria-label="Task">
        {#each tasks() as [id, n, icon]}<button aria-pressed={now === id} onclick={() => setTask(id)}><Icon name={icon} size={17} />{n}</button>{/each}
      </nav>
      {#if now === "annotate"}<div class="float subbar"><Tools /><i class="bar"></i><History /></div>{/if}
      {#if ui.card}
        <section class="float card left" aria-label={TITLE[now]}>
          <div class="head"><h2>{TITLE[now]}</h2>
            {#if now === "cells" && hasCells()}<Eye on={isOn("view.detections")} label="cells" flip={() => act("view.detections")} />{/if}
            <button class="icon" aria-label="Fold this card" title="Fold" onclick={() => (ui.card = false)}><Icon name="left" /></button></div>
          {#key now}<div class="scroll">{@render body()}</div>{/key}
        </section>
      {:else}
        <button class="float unfold" onclick={() => (ui.card = true)}><Icon name="layers" />{TITLE[now]} <small>{ui.features.length} annotations{hasCells() ? ", cells" : ""}</small></button>
      {/if}
      {#if details}<section class="float card right" aria-label="Selected annotation"><div class="scroll pad"><Details close /></div></section>{/if}
      {#if ui.film}
        <div class="float filmstrip" aria-label="Slides in this project"><Slides strip /><button class="icon" aria-label="Hide the slides" title="Hide" onclick={() => (ui.film = false)}><Icon name="down" /></button></div>
      {:else}
        <button class="float filmstrip shut" onclick={() => (ui.film = true)}><Icon name="up" size={14} />Slides</button>
      {/if}
      <div class="float corner">
        {#if ui.map}<Overview width={140} {stage} />{/if}
        <div class="line"><Zoom /><button class="icon" aria-pressed={ui.map} aria-label="Overview map" title="Overview map" onclick={() => (ui.map = !ui.map)}><Icon name="map" /></button></div>
      </div>
      {#if drawing}<div class="stage-tip" role="status">Drawing: {toolName}{drawClass ? `, labelled ${drawClass}` : ""}. Press Esc or pick Move to stop.</div>{/if}
    {:else}
      {#if !drawing && (ui.sheet || details)}
        <section class={["sheet", "low", { short: now === "compare" || now === "review" }]} aria-label={ui.sheet ? TITLE[now] : "Selected"}>
          <button class="grab" aria-label="Close panel" onclick={() => { if (!ui.sheet) act("objects.select", { ids: [] }); ui.sheet = false; }}></button>
          <div class="scroll">{#if ui.sheet}{@render body()}{:else}<div class="pad"><Details /></div>{/if}</div>
        </section>
      {/if}
      <nav class="float dock" aria-label="Task">
        {#if drawing}
          <button class="wide" onclick={() => act("tools.move")}><Icon name="close" />Stop drawing: {toolName}</button>
        {:else}
          {#each tasks() as [id, n, icon]}
            <button aria-label={n} aria-pressed={now === id && ui.sheet} class={{ here: now === id }} onclick={() => setTask(id)}><Icon name={icon} />{#if id === "look" && ui.features.length}<em>{ui.features.length}</em>{/if}<span>{n}</span></button>
          {/each}
        {/if}
      </nav>
    {/if}
    {/if}
    {#if ui.palette}<Palette />{/if}
  </div>
</div>
