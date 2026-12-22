<script>
  // 1. Canvas first: the slide fills the window; everything floats on it.
  // One card says what is on the slide, open from the start.
  import { m, slide, MODES, setMode, list, hasCells, selected, TOOLS } from "../lib/state.svelte.js";
  import Icon from "../parts/Icon.svelte"; import Tools from "../parts/Tools.svelte"; import ClassPicker from "../parts/ClassPicker.svelte";
  import History from "../parts/History.svelte"; import Zoom from "../parts/Zoom.svelte"; import Overview from "../parts/Overview.svelte";
  import Channels from "../parts/Channels.svelte"; import CellTypes from "../parts/CellTypes.svelte"; import Annotations from "../parts/Annotations.svelte";
  import Eye from "../parts/Eye.svelte"; import Details from "../parts/Details.svelte"; import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte"; import Explore from "../parts/Explore.svelte"; import Review from "../parts/Review.svelte";
  let card = $state(true), slidesOpen = $state(false), modesOpen = $state(false), map = $state(true);
  let open = $state({ image: true, ann: true, cells: false });
  $effect(() => { m.pad = m.phone ? { l: 0, r: 0, t: 60, b: 64 } : { l: card && m.mode !== "compare" ? 312 : 0, r: m.mode === "explore" || m.mode === "review" ? 312 : 0, t: 62, b: 66 }; });
  const image = $derived(slide().kind === "if" ? "Channels" : "Colour");
  const sheets = $derived([["ann", "Annotations", "layers"], ["image", image, "channels"], ["cells", "Cells", "cells"], ["draw", "Draw", "pen"]]);
  const flip = (id) => { m.sheet = m.sheet === id ? null : id; };
  const mode = $derived(MODES.find((x) => x.id === m.mode));
</script>
<header class="float where">
  <button class="slidename" aria-expanded={slidesOpen} onclick={() => (slidesOpen = !slidesOpen)}><i class="mark"></i><span><small>{slide().project}</small><strong>{slide().name}</strong></span><Icon name="down" size={16} /></button>
</header>
{#if slidesOpen}<div class="float slidemenu"><Slides compare done={() => (slidesOpen = false)} /></div>{/if}

{#if !m.phone}
  <nav class="float modes" aria-label="Mode">{#each MODES as x}<button aria-pressed={m.mode === x.id} onclick={() => setMode(x.id)}>{x.name}</button>{/each}</nav>
  <div class="float actions"><button class="find" onclick={() => (m.palette = true)}><Icon name="search" /><span>Find anything</span><kbd>⌘K</kbd></button></div>

  {#if m.mode === "compare"}<section class="float card left"><Compare /></section>
  {:else if card}
    <section class="float card left" aria-label="On this slide">
      <div class="head"><h2>On this slide</h2><button class="icon" aria-label="Fold this card" title="Fold" onclick={() => (card = false)}><Icon name="left" /></button></div>
      <div class="scroll">
        <div class="sec"><div class="sechead"><button class="fold" aria-expanded={open.ann} onclick={() => (open.ann = !open.ann)}><Icon name={open.ann ? "down" : "right"} size={14} />Annotations<small>{list().length}</small></button><Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} /></div>{#if open.ann}<Annotations />{/if}</div>
        {#if hasCells()}<div class="sec"><div class="sechead"><button class="fold" aria-expanded={open.cells} onclick={() => (open.cells = !open.cells)}><Icon name={open.cells ? "down" : "right"} size={14} />Cells<small>{m.slideTotal.toLocaleString()}</small></button><Eye on={m.cellsOn} label="cells" flip={() => { m.cellsOn = !m.cellsOn; if (m.cellsOn) open.cells = true; }} /></div>{#if open.cells}<CellTypes />{/if}</div>{/if}
        <div class="sec"><div class="sechead"><button class="fold" aria-expanded={open.image} onclick={() => (open.image = !open.image)}><Icon name={open.image ? "down" : "right"} size={14} />{image}{#if slide().kind === "if"}<small>{m.channels.filter((c) => c.on).length} of 12</small>{/if}</button></div>{#if open.image}<Channels />{/if}</div>
      </div>
    </section>
  {:else}<button class="float unfold" onclick={() => (card = true)}><Icon name="layers" />On this slide <small>{list().length} annotations{hasCells() ? ", cells" : ""}</small></button>{/if}

  {#if m.mode === "explore"}<section class="float card right"><div class="head"><h2>Explore cells</h2></div><div class="scroll pad"><Explore /></div></section>
  {:else if m.mode === "review"}<section class="float card right"><div class="head"><h2>Check annotations</h2></div><div class="scroll pad"><Review /></div></section>
  {:else if selected()}<section class="float card right"><div class="scroll pad"><Details close /></div></section>{/if}

  <div class="float dock"><Tools /><i class="bar"></i><ClassPicker up /><i class="bar"></i><History /></div>
  <div class="float corner">{#if map}<Overview width={140} />{/if}<div class="line"><Zoom /><button class="icon" aria-pressed={map} aria-label="Overview map" title="Overview map" onclick={() => (map = !map)}><Icon name="map" /></button></div></div>
{:else}
  <div class="float actions"><button aria-label="Find anything" onclick={() => (m.palette = true)}><Icon name="search" /></button><button aria-expanded={modesOpen} aria-label="Mode: {mode.name}" onclick={() => (modesOpen = !modesOpen)}><Icon name={mode.icon} /><Icon name="down" size={14} /></button></div>
  {#if modesOpen}<ul class="menu modemenu">{#each MODES as x}<li><button aria-pressed={m.mode === x.id} onclick={() => { setMode(x.id); modesOpen = false; m.sheet = x.id === "slide" ? null : "mode"; }}><Icon name={x.icon} />{x.name}</button></li>{/each}</ul>{/if}
  {#if m.sheet || (selected() && m.mode === "slide" && m.tool === "move")}
    <section class={["sheet", { low: !m.sheet }]} aria-label="Panel"><button class="grab" aria-label="Close panel" onclick={() => { if (!m.sheet) m.selected = null; m.sheet = null; }}></button><div class="scroll pad">
      {#if m.sheet === "image"}<Channels />{:else if m.sheet === "ann"}<div class="sechead"><h2>Annotations</h2><Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} /></div><Annotations />
      {:else if m.sheet === "cells"}<div class="sechead"><h2>Cells <small>{hasCells() ? m.slideTotal.toLocaleString() : ""}</small></h2>{#if hasCells()}<Eye on={m.cellsOn} label="cells" flip={() => (m.cellsOn = !m.cellsOn)} />{/if}</div><CellTypes />
      {:else if m.sheet === "draw"}<Tools labels skipMove /><div class="line"><ClassPicker up /><History /></div>
      {:else if m.sheet === "mode"}{#if m.mode === "compare"}<Compare />{:else if m.mode === "explore"}<Explore />{:else}<Review />{/if}
      {:else}<Details />{/if}
    </div></section>
  {/if}
  <nav class="float dock" aria-label="Panels">{#if m.tool !== "move"}<button class="wide" onclick={() => (m.tool = "move")}><Icon name="close" />Stop drawing: {TOOLS.find((t) => t.id === m.tool).name}</button>{:else}{#each sheets as [id, n, icon]}<button aria-pressed={m.sheet === id} onclick={() => flip(id)}><Icon name={icon} />{#if id === "ann" && list().length}<em>{list().length}</em>{/if}<span>{n}</span></button>{/each}{/if}</nav>
{/if}
