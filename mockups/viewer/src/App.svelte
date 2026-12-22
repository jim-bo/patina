<script>
  // The chooser around the mockup: which layout, at which size.
  import { onMount } from "svelte";
  import { m, hasCells } from "./lib/state.svelte.js";
  import Stage from "./parts/Stage.svelte"; import Palette from "./parts/Palette.svelte";
  import Canvas from "./layouts/Canvas.svelte"; import Workbench from "./layouts/Workbench.svelte"; import Task from "./layouts/Task.svelte";
  const LAYOUTS = [
    { id: "canvas", hash: "canvas-first", name: "Canvas first", idea: "The slide fills the window. One card lists everything on it, and is open when you arrive." },
    { id: "bench", hash: "workbench", name: "Workbench", idea: "Named places down the left, facts on the right. Nothing covers the tissue." },
    { id: "task", hash: "by-task", name: "By task", idea: "Say what you came to do and see only the controls for that. Slides run along the bottom." },
  ];
  const SIZES = [["fit", "Fill"], ["laptop", "Laptop"], ["phone", "Phone"]];
  let size = $state("fit"), W = $state(0), H = $state(0);
  const read = () => { const l = LAYOUTS.find((x) => "#" + x.hash === location.hash); if (l) m.layout = l.id; };
  read();
  const now = $derived(LAYOUTS.find((l) => l.id === m.layout));
  // A narrow pane shows the laptop size scaled down; a phone shows the phone.
  const real = $derived(size === "fit" ? (W < 640 ? "full" : W < 1080 ? "laptop" : "full") : size === "phone" && W < 640 ? "full" : size);
  const dim = $derived(real === "laptop" ? [1280, 800] : real === "phone" ? [390, 844] : [W, H]);
  const k = $derived(real === "full" ? 1 : Math.min(real === "laptop" ? 1.4 : 1.15, (W - 24) / dim[0], (H - 24) / dim[1]));
  $effect.pre(() => { const p = dim[0] < 720; if (W && p !== m.phone) { m.phone = p; m.sheet = null; } });
  function pick(l) { m.layout = l.id; m.sheet = null; m.tool = "move"; history.replaceState(null, "", "#" + l.hash); }
  onMount(() => { addEventListener("hashchange", read); return () => removeEventListener("hashchange", read); });
</script>
<div class="chooser">
  <div class="which" role="group" aria-label="Layout">{#each LAYOUTS as l, i}<button aria-pressed={m.layout === l.id} onclick={() => pick(l)}><b>{i + 1}</b>{l.name}</button>{/each}</div>
  <p>{now.idea}</p>
  <div class="size" role="group" aria-label="Screen size">{#each SIZES as [id, n]}<button aria-pressed={size === id} onclick={() => (size = id)}>{n}</button>{/each}</div>
</div>
<div class={["room", real]} bind:clientWidth={W} bind:clientHeight={H}>
  {#if W}
    <div class="holder" style:width="{dim[0] * k}px" style:height="{dim[1] * k}px">
      <div class={["app", m.layout, { phone: m.phone }]} style:width="{dim[0]}px" style:height="{dim[1]}px" style:transform={k === 1 ? null : `scale(${k})`}>
        <Stage />
        {#key m.phone}{#if m.layout === "canvas"}<Canvas />{:else if m.layout === "bench"}<Workbench />{:else}<Task />{/if}{/key}
        {#if m.toast}<div class="toast" role="status">{m.toast}</div>{/if}
        {#if m.palette}<Palette />{/if}
      </div>
    </div>
  {/if}
</div>
