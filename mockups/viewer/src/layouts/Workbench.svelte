<script>
  // 2. Workbench: named places down the left, facts on the right, tools
  // over the slide. Nothing covers the tissue.
  import { m, slide, setMode, list, hasCells, selected, area } from "../lib/state.svelte.js";
  import Icon from "../parts/Icon.svelte"; import Tools from "../parts/Tools.svelte"; import ClassPicker from "../parts/ClassPicker.svelte";
  import History from "../parts/History.svelte"; import Zoom from "../parts/Zoom.svelte"; import Overview from "../parts/Overview.svelte";
  import Channels from "../parts/Channels.svelte"; import CellTypes from "../parts/CellTypes.svelte"; import Annotations from "../parts/Annotations.svelte";
  import Eye from "../parts/Eye.svelte"; import Details from "../parts/Details.svelte"; import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte"; import Explore from "../parts/Explore.svelte"; import Review from "../parts/Review.svelte";
  import { untrack } from "svelte";
  let tab = $state("ann"), left = $state(!m.phone), right = $state(true);
  const RAIL = $derived([["slides", "Slides", "slides"], ["image", slide().kind === "if" ? "Channels" : "Colour", "channels"], ["ann", "Annotations", "layers", list().length], ["cells", "Cells", "cells"], ["compare", "Compare", "compare"], ["review", "Review", "review"]]);
  const title = $derived({ slides: "Slides in this project", image: slide().kind === "if" ? "Channels" : "Colour", ann: "Annotations", cells: "Cells", compare: "Compare", review: "Check annotations" }[tab]);
  const modeOf = { cells: "explore", compare: "compare", review: "review" };
  $effect(() => { m.pad = { l: 0, r: 0, t: 24, b: 24 }; });
  // A mode chosen elsewhere (search, another layout) opens its place here.
  $effect(() => { const t = { explore: "cells", compare: "compare", review: "review" }[m.mode]; if (t) { tab = t; left = true; } });
  function go(id) {
    if (tab === id && left) { left = false; if (m.phone && m.mode !== "compare") setMode("slide"); return; }
    tab = id; left = true;
    const mode = modeOf[id] ?? "slide";
    if (mode !== m.mode && !(mode === "explore" && !hasCells())) setMode(mode);
  }
</script>
<header class="top">
  <i class="mark"></i><button class="crumb" onclick={() => go("slides")}><span>{slide().project}</span><b>{slide().name}</b></button>
  <button class="find" onclick={() => (m.palette = true)}><Icon name="search" /><span>Find anything you can do</span><kbd>⌘K</kbd></button>
  {#if !m.phone}<button class="icon" aria-pressed={right} aria-label="Details panel" title="Details panel" onclick={() => (right = !right)}><Icon name="panel" /></button>{/if}
</header>
<nav class="rail" aria-label="Places">{#each RAIL as [id, n, icon, count]}<button aria-pressed={tab === id && left} onclick={() => go(id)}><Icon name={icon} size={20} />{#if count}<em>{count}</em>{/if}<span>{n}</span></button>{/each}</nav>
{#if left}
  <section class="side" aria-label={title}>
    <div class="head"><h2>{title}</h2>{#if tab === "ann"}<Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} />{:else if tab === "cells" && hasCells()}<Eye on={m.cellsOn} label="cells" flip={() => (m.cellsOn = !m.cellsOn)} />{/if}<button class="icon" aria-label="Close panel" onclick={() => (left = false)}><Icon name={m.phone ? "down" : "left"} /></button></div>
    <div class="scroll pad">
      {#if tab === "slides"}<Slides compare />
      {:else if tab === "image"}<Channels />
      {:else if tab === "ann"}<Annotations />
        {#if list().length}<label class="opt"><input type="checkbox" bind:checked={m.names} /> Show names on the slide</label><label class="opt">Fill <input type="range" min="0" max="0.6" step="0.01" bind:value={m.fill} /></label>{/if}
        {#if m.phone}<Details />{/if}
      {:else if tab === "cells"}<CellTypes />{#if hasCells()}<h3>Plot two markers</h3><Explore />{/if}
      {:else if tab === "compare"}<Compare />{:else}<Review />{/if}
    </div>
  </section>
{/if}
<div class="toolrow"><Tools /><ClassPicker /><History /><i class="grow"></i><Zoom /></div>
{#if right && !m.phone}
  <aside class="info" aria-label="Details">
    <div class="mapbox"><Overview width={216} /></div>
    <div class="scroll pad">
      {#if selected()}<Details close />{:else}
        <h2>This slide</h2>
        <dl><dt>Stain</dt><dd>{slide().stain}</dd><dt>Size</dt><dd>{(slide().w * slide().um / 1000).toFixed(1)} × {(slide().h * slide().um / 1000).toFixed(1)} mm</dd><dt>Pixel</dt><dd>{slide().um} µm</dd><dt>Drawn</dt><dd>{list().length}</dd><dt>Cells</dt><dd>{hasCells() ? m.slideTotal.toLocaleString() : "Not found yet"}</dd></dl>
        <p class="facts">Click an annotation to see its size and the cells inside it.</p>
      {/if}
    </div>
  </aside>
{/if}
{#if !m.phone}<footer class="status"><span>{m.cursor ? `x ${Math.round(m.cursor[0]).toLocaleString()}, y ${Math.round(m.cursor[1]).toLocaleString()}` : "Point at the slide"}</span><span>{m.cellsOn && hasCells() ? `${m.slideTotal.toLocaleString()} cells shown` : "Cells hidden"}</span><i class="grow"></i><span>{m.undo.length ? "Saved just now" : "All changes saved"}</span></footer>{/if}
