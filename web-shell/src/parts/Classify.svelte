<script>
  // Classify every cell by one measurement against a threshold, as
  // QuPath's single-measurement classifier.
  import { ui, act } from "../lib/shell.svelte.js";
  const measurements = $derived(ui.summary?.measurements ?? []);
  let by = $state("");
  let threshold = $state(0);
  let above = $state("Positive");
  let below = $state("Negative");
  let result = $state(null);
  const stats = $derived(measurements.find((m) => m.name === by));
  $effect(() => { if (!by && measurements.length) by = measurements[0].name; });
  $effect(() => { if (stats) threshold = Number(stats.mean.toFixed(2)); });
  const num = (x) => (x == null ? "" : Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
  async function classify() {
    const r = await act("detections.classify", { measurement: by, threshold: Number(threshold), above, below });
    if (r) result = r;
  }
</script>
{#if measurements.length}
  <details class="fold-sec">
    <summary>Classify by one measurement</summary>
    <div class="form">
      <label>Measurement
        <select bind:value={by}>{#each measurements as m (m.name)}<option value={m.name}>{m.name.replace("^2", "²")}</option>{/each}</select>
      </label>
      {#if stats}
        <label>Threshold <small>{num(stats.min)} to {num(stats.max)}, mean {num(stats.mean)}</small>
          <input type="range" min={stats.min} max={stats.max} step="any" bind:value={threshold} aria-label="Threshold slider" />
          <input type="number" step="any" bind:value={threshold} aria-label="Threshold value" />
        </label>
      {/if}
      <div class="axes">
        <label>At or above <input bind:value={above} /></label>
        <label>Below <input bind:value={below} /></label>
      </div>
      <button class="solid" onclick={classify}>Classify cells</button>
      {#if result}<p class="facts">{Object.entries(result).map(([k, n]) => `${n.toLocaleString()} ${k}`).join(", ")}.</p>{/if}
    </div>
  </details>
{/if}
