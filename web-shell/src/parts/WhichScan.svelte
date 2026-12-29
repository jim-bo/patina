<script>
  // Asked where several scans of a kind could be meant, and their files
  // don't say which is of the same examination.
  import { which, answer } from "../lib/flip.svelte.js";
  import { nameOf } from "../lib/images.svelte.js";

  let dialog = $state(null);
  $effect(() => {
    if (which.asked) dialog?.showModal();
    else dialog?.close();
  });
</script>

<dialog class="ask" bind:this={dialog} aria-labelledby="ask-which" onclose={() => which.asked && answer(null)}>
  {#if which.asked}
    {@const { label, from, of } = which.asked}
    <h2 id="ask-which">{of.length > 1 ? `Which ${label}?` : `Use this ${label}?`}</h2>
    <p>Nothing in the files says that {of.length > 1 ? `any ${label} here` : `it`} is of the same examination as the {from.label} “{nameOf(from)}”.</p>
    <ul class="choices">{#each of as i (i.key)}<li><button onclick={() => answer(i)}><strong>{nameOf(i)}</strong>{#if i.detail}<small>{i.detail}</small>{/if}</button></li>{/each}</ul>
    <div class="line"><button onclick={() => answer(null)}>Cancel</button></div>
  {/if}
</dialog>
