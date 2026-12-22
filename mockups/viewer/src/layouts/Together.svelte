<script>
  // Round 2: the slide fills the window (from Canvas first), and the task
  // tabs decide what the one floating card holds (from By task).
  import { m, slide, setMode, list, hasCells, selected, TOOLS, CLASSES } from "../lib/state.svelte.js";
  import Icon from "../parts/Icon.svelte"; import Tools from "../parts/Tools.svelte";
  import History from "../parts/History.svelte"; import Zoom from "../parts/Zoom.svelte"; import Overview from "../parts/Overview.svelte";
  import Channels from "../parts/Channels.svelte"; import CellTypes from "../parts/CellTypes.svelte"; import Annotations from "../parts/Annotations.svelte";
  import Eye from "../parts/Eye.svelte"; import Details from "../parts/Details.svelte"; import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte"; import Explore from "../parts/Explore.svelte"; import Review from "../parts/Review.svelte";
  const TASKS = [["look", "Look", "eye"], ["annotate", "Annotate", "pen"], ["cells", "Cells", "cells"], ["compare", "Compare", "compare"], ["review", "Review", "review"]];
  const TITLE = { look: "On this slide", annotate: "Annotations", cells: "Cells", compare: "Compare two slides", review: "Check annotations" };
  const now = $derived({ compare: "compare", explore: "cells", review: "review" }[m.mode] ?? (m.task === "annotate" ? "annotate" : "look"));
  let card = $state(true), film = $state(!m.phone), map = $state(true);
  let open = $state({ ann: true, cells: false, image: true });
  const drawing = $derived(m.tool !== "move");
  const details = $derived(!!selected() && m.mode === "slide");
  $effect(() => { m.pad = m.phone ? { l: 0, r: 0, t: 60, b: m.sheet ? m.stage.h * 0.47 : 70 } : { l: card ? 312 : 0, r: 0, t: now === "annotate" ? 118 : 64, b: film ? 80 : 60 }; });
  function go(id) {
    if (m.phone && id === now && m.sheet) { m.sheet = null; return; }
    if (id === "cells" && !hasCells()) { setMode("explore"); return; }
    m.task = id; setMode({ compare: "compare", cells: "explore", review: "review" }[id] ?? "slide");
    card = true; if (m.phone) { m.sheet = "task"; if (id !== "review") m.selected = null; }
  }
  const sections = $derived([["ann", "Annotations", `${list().length}`], ...(hasCells() ? [["cells", "Cells", m.slideTotal.toLocaleString()]] : []), ["image", slide().kind === "if" ? "Channels" : "Colour", slide().kind === "if" ? `${m.channels.filter((c) => c.on).length} of 12` : ""]]);
</script>

{#snippet body()}
  {#if now === "look"}
    {#each sections as [id, name, count]}
      <div class="sec"><div class="sechead"><button class="fold" aria-expanded={open[id]} onclick={() => (open[id] = !open[id])}><Icon name={open[id] ? "down" : "right"} size={14} />{name}<small>{count}</small></button>
        {#if id === "ann"}<Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} />{:else if id === "cells"}<Eye on={m.cellsOn} label="cells" flip={() => { m.cellsOn = !m.cellsOn; if (m.cellsOn) open.cells = true; }} />{/if}</div>
        {#if open[id]}{#if id === "ann"}<Annotations />{:else if id === "cells"}<CellTypes />{:else}<Channels />{/if}{/if}</div>
    {/each}
  {:else}<div class="pad">
    {#if now === "annotate"}
      {#if m.phone}<Tools labels skipMove />{/if}
      <h3>New shapes are labelled</h3>
      <div class="chips" role="group" aria-label="Class for new shapes">{#each CLASSES as c}<button aria-pressed={m.cls === c.name} onclick={() => (m.cls = c.name)}><i class="dot" style:background={c.color}></i>{c.name}</button>{/each}</div>
      <div class="sechead drawn"><h3>Drawn so far <small>{list().length}</small></h3>{#if m.phone}<History />{/if}<Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} /></div><Annotations />
    {:else if now === "cells"}<CellTypes /><h3>Plot two markers</h3><Explore />
    {:else if now === "compare"}<Compare />{#if slide().kind === "if"}<h3>Channels</h3><Channels />{/if}
    {:else}<Review />{/if}
  </div>{/if}
{/snippet}

<header class="float where">
  <button class="slidename" aria-expanded={film} title="Slides in this project" onclick={() => (film = !film)}><i class="mark"></i><span><small>{slide().project}</small><strong>{slide().name}</strong></span><Icon name={film ? "up" : "down"} size={16} /></button>
</header>
<div class="float actions"><button class="find" aria-label="Find anything" onclick={() => (m.palette = true)}><Icon name="search" />{#if !m.phone}<span>Find anything</span><kbd>⌘K</kbd>{/if}</button></div>

{#if !m.phone}
  <nav class="float modes tasktabs" aria-label="Task">{#each TASKS as [id, n, icon]}<button aria-pressed={now === id} onclick={() => go(id)}><Icon name={icon} size={17} />{n}</button>{/each}</nav>
  {#if now === "annotate"}<div class="float subbar"><Tools /><i class="bar"></i><History /></div>{/if}
  {#if card}
    <section class="float card left" aria-label={TITLE[now]}>
      <div class="head"><h2>{TITLE[now]}</h2>{#if now === "cells"}<Eye on={m.cellsOn} label="cells" flip={() => (m.cellsOn = !m.cellsOn)} />{/if}<button class="icon" aria-label="Fold this card" title="Fold" onclick={() => (card = false)}><Icon name="left" /></button></div>
      {#key now}<div class="scroll">{@render body()}</div>{/key}
    </section>
  {:else}<button class="float unfold" onclick={() => (card = true)}><Icon name="layers" />{TITLE[now]} <small>{list().length} annotations{hasCells() ? ", cells" : ""}</small></button>{/if}
  {#if details}<section class="float card right"><div class="scroll pad"><Details close /></div></section>{/if}
  {#if film}<div class="float filmstrip" aria-label="Slides in this project"><Slides strip /><button class="icon" aria-label="Hide the slides" title="Hide" onclick={() => (film = false)}><Icon name="down" /></button></div>
  {:else}<button class="float filmstrip shut" onclick={() => (film = true)}><Icon name="up" size={14} />Slides</button>{/if}
  <div class="float corner">{#if map}<Overview width={140} />{/if}<div class="line"><Zoom /><button class="icon" aria-pressed={map} aria-label="Overview map" title="Overview map" onclick={() => (map = !map)}><Icon name="map" /></button></div></div>
{:else}
  {#if film}<div class="float slidemenu"><Slides done={() => (film = false)} /></div>{/if}
  {#if !drawing && (m.sheet || details)}
    <section class={["sheet", "low", { short: now === "compare" || now === "review" }]} aria-label={m.sheet ? TITLE[now] : "Selected"}>
      <button class="grab" aria-label="Close panel" onclick={() => { if (!m.sheet) m.selected = null; m.sheet = null; }}></button>
      <div class="scroll">{#if m.sheet}{@render body()}{:else}<div class="pad"><Details /></div>{/if}</div>
    </section>
  {/if}
  <nav class="float dock" aria-label="Task">
    {#if drawing}<button class="wide" onclick={() => (m.tool = "move")}><Icon name="close" />Stop drawing: {TOOLS.find((t) => t.id === m.tool).name}</button>
    {:else}{#each TASKS as [id, n, icon]}<button aria-pressed={now === id && !!m.sheet} class={{ here: now === id }} onclick={() => go(id)}><Icon name={icon} />{#if id === "look" && list().length}<em>{list().length}</em>{/if}<span>{n}</span></button>{/each}{/if}
  </nav>
{/if}
