<script>
  // Compare: a second slide beside this one, side by side (stacked on a
  // phone), moving together or each on its own.
  import { viewer, run } from "../lib/viewer.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { ui, act, keys } from "../lib/shell.svelte.js";
  let state = $state(null);
  const refresh = () => run("compare.state").then((s) => (state = s)).catch(() => (state = null));
  $effect(() => {
    keys.mode;
    keys.slide;
    refresh();
  });
  const others = $derived(ui.slides.filter((s) => s.id !== route.slide));
  const panes = $derived(state?.panes ?? []);
  const other = $derived(panes[1]?.slide ?? panes[1]?.id ?? "");
  const link = $derived(state?.link ?? state?.link_mode ?? "off");
  const stacked = $derived(state?.rows === 2 || state?.layout?.[0] === 2);
  async function open(id) {
    if (!id) {
      await act("compare.layout", { rows: 1, cols: 1 });
    } else {
      await act("compare.open", { slide: id, pane: 1 });
      if (ui.phone) await act("compare.layout", { rows: 2, cols: 1 });
    }
    refresh();
  }
  const arrange = (rows, cols) => act("compare.layout", { rows, cols }).then(refresh);
  const linkTo = (mode) => act("compare.link", { mode }).then(refresh);
</script>
<div class="compare">
  <label>Compare with
    <select value={others.find((s) => s.id === other || s.name === other)?.id ?? ""} onchange={(e) => open(e.currentTarget.value)}>
      <option value="">Pick a slide…</option>
      {#each others as s (s.id)}<option value={s.id}>{s.name}</option>{/each}
    </select>
  </label>
  {#if panes.length > 1}
    <div class="seg" role="group" aria-label="How to show them">
      <button aria-pressed={!stacked} onclick={() => arrange(1, 2)}>Side by side</button>
      <button aria-pressed={stacked} onclick={() => arrange(2, 1)}>Stacked</button>
    </div>
    <div class="seg" role="group" aria-label="How they move">
      <button aria-pressed={link === "off"} onclick={() => linkTo("off")}>Each on its own</button>
      <button aria-pressed={link !== "off"} onclick={() => linkTo("physical")}>Together</button>
    </div>
    <p class="facts">{link === "off" ? "Each side moves on its own." : "Both move together, by position on the glass."}</p>
    <button class="quiet" onclick={() => open("")}>Stop comparing</button>
  {:else if !others.length}
    <p class="facts">This project has only one slide.</p>
  {/if}
</div>
