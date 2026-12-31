<script>
  // Classify every cell by one measurement against a threshold, as
  // QuPath's single-measurement classifier.
  import { viewer } from "../lib/viewer.svelte.js";
  import { ui, act, keys } from "../lib/shell.svelte.js";
  const uid = $props.id();
  const measurements = $derived(ui.summary?.measurements ?? []);
  let by = $state("");
  // Empty until the person sets it: any number put here, such as the mean,
  // would split every slide near the middle and read as a finding.
  let threshold = $state(null);
  // Positive is a word for a stain. A nucleus is not positive for its area,
  // so there the names say only which side is which, until someone writes
  // better ones.
  const STAIN = /^Gene: | (mean|median|max|min|sum|std\.? ?dev\.?)$/i;
  // A click on a name is to write another one over it.
  const all = (e) => e.currentTarget.select();
  const suggested = $derived(!by || STAIN.test(by) ? ["Positive", "Negative"] : ["High", "Low"]);
  let written = $state([null, null]);
  const above = $derived(written[0] ?? suggested[0]), below = $derived(written[1] ?? suggested[1]);
  let result = $state(null);
  const stats = $derived(measurements.find((m) => m.name === by));
  $effect(() => {
    if (ui.summary && by && !measurements.some((m) => m.name === by)) by = "";
  });
  // Another measurement or slide needs a threshold of its own. New classes
  // on the same cells don't.
  $effect(() => {
    by;
    keys.slide;
    threshold = null;
    result = null;
  });
  const set = $derived(threshold != null && threshold !== "" && Number.isFinite(Number(threshold)));
  const first = $derived(!by ? "Choose a measurement first" : !set ? "Set a threshold first" : undefined);
  const num = (x) => (x == null ? "" : Math.abs(x) >= 100 ? Math.round(x).toLocaleString() : Number(x).toFixed(2));
  async function classify() {
    if (first) return;
    const at = Number(threshold);
    const r = await act("detections.classify", { measurement: by, threshold: at, above, below });
    // The message with Undo says how many had another class.
    const counts = Object.entries(r ?? {}).filter(([k]) => !k.startsWith("had another class"));
    if (r) result = { by, at, counts, cells: viewer.page?.slide?.detections };
  }
  // It says what is on the slide: finding cells again, another class for one
  // or Undo can end that, and Redo brings it back.
  const holds = $derived.by(() => {
    if (!result || !ui.summary || ui.summary.count !== result.cells) return false;
    // Cells left as they were can have had one of the two names before.
    const split = result.counts.filter(([k]) => !k.startsWith("not measured"));
    const some = split.length < result.counts.length;
    const now = (k) => ui.summary.classes[k] ?? 0;
    return split.every(([k, n]) => (some ? now(k) >= n : now(k) === n));
  });
</script>
{#if measurements.length}
  <details class="fold-sec">
    <summary>Classify by one measurement</summary>
    <div class="form">
      <label>Measurement
        <select bind:value={by}>
          <option value="">Choose a measurement…</option>
          {#each measurements as m (m.name)}<option value={m.name}>{m.name.replace("^2", "²")}</option>{/each}
        </select>
      </label>
      {#if stats}
        <label>Threshold <small>{num(stats.min)} to {num(stats.max)}, mean {num(stats.mean)}</small>
          <input type="range" min={stats.min} max={stats.max} step="any" value={set ? threshold : stats.min} oninput={(e) => (threshold = Number(Number(e.currentTarget.value).toPrecision(3)))} aria-label="Threshold slider" aria-describedby="{uid}-threshold-hint" />
          <input type="number" step="any" bind:value={threshold} placeholder="Not set" aria-label="Threshold value" aria-describedby="{uid}-threshold-hint" />
        </label>
        <p id="{uid}-threshold-hint" class="facts">Find cells you are sure of on both sides, and set it between them. The mean is not a cut-off.</p>
      {/if}
      <div class="axes">
        <label>At or above <input onfocus={all} bind:value={() => above, (v) => (written[0] = v)} /></label>
        <label>Below <input onfocus={all} bind:value={() => below, (v) => (written[1] = v)} /></label>
      </div>
      <button class="solid" disabled={!!first} title={first} onclick={classify}>Classify cells</button>
      {#if holds}<p class="facts">{result.by.replace("^2", "²")}, split at {result.at.toLocaleString(undefined, { maximumSignificantDigits: 6 })}: {result.counts.map(([k, n]) => `${n.toLocaleString()} ${k}`).join(", ")}.</p>{/if}
    </div>
  </details>
{/if}
