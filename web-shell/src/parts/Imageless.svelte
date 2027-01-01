<script>
  // The patients that a table names and no slide or scan is of: nothing here
  // counts them. The words are those of Imageless::said in the core.
  import { pts } from "../lib/patients.svelte.js";
  let { of: none } = $props();
  const list = (all, n) => all.slice(0, 5).join(", ") + (n > 5 ? ` and ${(n - 5).toLocaleString("en")} more` : "");
  const one = $derived(none?.count === 1);
</script>

{#if none}
  <p class="note" role="note">{one ? "1 patient" : `${none.count.toLocaleString("en")} patients`}{pts.text.trim() ? " with such a name" : ""} in {list(none.tables, none.tables.length)} {one ? "has" : "have"} no slide or scan here and {one ? "is" : "are"} not counted: {list(none.patients, none.count)}.</p>
{/if}

<style>
  .note { border-left: 3px solid #e9b35a; padding: 2px 0 2px 12px; margin: 0 0 14px; max-width: 80ch; overflow-wrap: anywhere; }
</style>
