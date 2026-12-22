<script>
  // 3. By task: say what you came to do, get only the controls for that.
  import { m, slide, setMode, list, hasCells, selected } from "../lib/state.svelte.js";
  import Icon from "../parts/Icon.svelte"; import Tools from "../parts/Tools.svelte"; import History from "../parts/History.svelte"; import Zoom from "../parts/Zoom.svelte"; import Overview from "../parts/Overview.svelte";
  import Channels from "../parts/Channels.svelte"; import CellTypes from "../parts/CellTypes.svelte"; import Annotations from "../parts/Annotations.svelte";
  import Eye from "../parts/Eye.svelte"; import Details from "../parts/Details.svelte"; import Slides from "../parts/Slides.svelte";
  import Compare from "../parts/Compare.svelte"; import Explore from "../parts/Explore.svelte"; import Review from "../parts/Review.svelte";
  import { CLASSES } from "../lib/state.svelte.js";
  const TASKS = [["look", "Look", "eye"], ["annotate", "Annotate", "pen"], ["cells", "Cells", "cells"], ["compare", "Compare", "compare"], ["review", "Review", "review"]];
  const now = $derived({ compare: "compare", explore: "cells", review: "review" }[m.mode] ?? (m.task === "annotate" ? "annotate" : "look"));
  let film = $state(true);
  $effect(() => { m.pad = { l: 0, r: 0, t: 30, b: 30 }; });
  function go(id) { m.task = id; setMode({ compare: "compare", cells: "explore", review: "review" }[id] ?? "slide"); }
</script>
<header class="top">
  <i class="mark"></i><div class="crumb"><span>{slide().project}</span><b>{slide().name}</b></div>
  <nav class="tasks" aria-label="Task">{#each TASKS as [id, n, icon]}<button aria-pressed={now === id} onclick={() => go(id)}><Icon name={icon} />{n}</button>{/each}</nav>
  <button class="find" aria-label="Find anything" onclick={() => (m.palette = true)}><Icon name="search" /><kbd>⌘K</kbd></button>
</header>
<section class="side" aria-label="{now} controls"><div class="scroll pad">
  {#if now === "look"}
    {#if !m.phone}<div class="mapbox"><Overview width={250} /></div>{/if}
    <h2>{slide().kind === "if" ? "Channels" : "Colour"}</h2><Channels />
    <h2>Show on top</h2>
    <button class="switch" role="switch" aria-checked={m.annOn} onclick={() => (m.annOn = !m.annOn)}><span>Annotations <small>{list().length}</small></span><i></i></button>
    {#if hasCells()}<button class="switch" role="switch" aria-checked={m.cellsOn} onclick={() => (m.cellsOn = !m.cellsOn)}><span>Cells <small>{m.slideTotal.toLocaleString()}</small></span><i></i></button>{#if m.cellsOn}<CellTypes style={false} />{/if}{/if}
  {:else if now === "annotate"}
    <h2>Draw a</h2><Tools labels skipMove />
    <h2>Labelled as</h2><div class="chips" role="group" aria-label="Class for new shapes">{#each CLASSES as c}<button aria-pressed={m.cls === c.name} onclick={() => { m.cls = c.name; if (m.tool === "move") m.tool = "free"; }}><i class="dot" style:background={c.color}></i>{c.name}</button>{/each}</div>
    <div class="sechead"><h2>Annotations <small>{list().length}</small></h2><History /><Eye on={m.annOn} label="annotations" flip={() => (m.annOn = !m.annOn)} /></div><Annotations />
    {#if selected()}<h2>Selected</h2><Details />{/if}
  {:else if now === "cells"}
    <div class="sechead"><h2>Cell types</h2><Eye on={m.cellsOn} label="cells" flip={() => (m.cellsOn = !m.cellsOn)} /></div><CellTypes /><h2>Plot two markers</h2><Explore />
  {:else if now === "compare"}<h2>Compare two slides</h2><Compare />{#if slide().kind === "if"}<h2>Channels</h2><Channels />{/if}
  {:else}<h2>Check each annotation</h2><Review />{/if}
</div></section>
<div class="corner float"><Zoom /></div>
{#if !m.phone}
  {#if film}<div class="film"><Slides strip /><button class="icon" aria-label="Hide the slide strip" title="Hide" onclick={() => (film = false)}><Icon name="down" /></button></div>
  {:else}<button class="film shut" onclick={() => (film = true)}><Icon name="up" size={14} />Slides in this project</button>{/if}
{/if}
