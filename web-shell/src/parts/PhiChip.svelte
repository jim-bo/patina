<script>
  // A slide's PHI chip: its short word, and what that means for who points at
  // it or listens to it.
  import { PHI } from "../lib/phi.js";
  let { standing } = $props();
  const now = $derived(PHI[standing]);
</script>

{#if now}<span class={["phi", now.tone]} title={now.says}>{now.chip}<span class="sr-only">: {now.says}</span></span>{/if}

<style>
  .phi { display: inline-block; width: fit-content; padding: 3px 7px; border-radius: 5px; font: 650 12px/1.2 system-ui; }
  .bad { background: #f85149; color: #000; }
  .warn { background: #e3a008; color: #000; }
  .quiet { background: #0008; color: #babfc3; }
</style>
