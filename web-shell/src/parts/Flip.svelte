<script>
  // CT | H&E | side by side: one press between a patient's scans and
  // slides. Everything stays open underneath, so each comes back as it was.
  import { route } from "../lib/router.svelte.js";
  import { flip, shows, openKind, sideBySide } from "../lib/flip.svelte.js";
  import Icon from "./Icon.svelte";
  const both = $derived(!!(route.slide && route.scan));
</script>
{#each flip.kinds as k (k.label)}
  <button aria-pressed={!both && shows(k)} title={both ? `Only the ${k.label}` : `${k.label} (X for the next)`} onclick={() => openKind(k)}>{k.label}</button>
{/each}
{#if flip.pair}
  <button class="both" aria-pressed={both} aria-label="Side by side" title="Side by side (\)" onclick={sideBySide}><Icon name="compare" /></button>
{/if}
