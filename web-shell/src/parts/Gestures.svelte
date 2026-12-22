<script>
  // What scrolling, dragging (or, on a phone, swiping) do over a scan or a
  // slide: says it, and changes it.
  import { ui, say } from "../lib/shell.svelte.js";
  import { CHOICES, WORD, NAME, does, choose } from "../lib/gestures.svelte.js";
  let { kind } = $props();
  const rows = $derived((ui.phone ? ["swipe"] : ["scroll", "drag"]).filter((g) => CHOICES[kind][g]));
</script>
{#each rows as g (g)}
  <div class="habit"><span>{NAME[g]}</span>
    <div class="seg" role="group" aria-label="{NAME[g]} on a {kind}">
      {#each CHOICES[kind][g] as what (what)}<button aria-label="{NAME[g]}: {WORD[what]}" aria-pressed={does(kind, g) === what} onclick={() => choose(kind, g, what).catch(say)}>{WORD[what]}</button>{/each}
    </div>
  </div>
{/each}
