<script>
  // What an agent outlined on this scan: one line for each, which goes to
  // its slice. None of it is saved, and the list says so.
  import { agentMarks, goToAgentMark, removeAgentMarks, keepAgentMark } from "../lib/agentmarks.svelte.js";
  import { findings, sizeOf, sizeSaid, unmeasured } from "../lib/findings.svelte.js";
  import { viewer } from "../lib/viewer.svelte.js";
  import Icon from "./Icon.svelte";

  const picked = $derived(agentMarks.list.find((m) => m.selected));
  const here = (m) => m.series_index === viewer.page?.series?.current;
  let dialog = $state(null);
  let keeping = $state(false);
  async function keepIt() {
    keeping = true;
    await keepAgentMark(picked);
    keeping = false;
  }
</script>

<p class="facts">Drawn by an AI, so check it. Not saved: it goes when you leave this scan or reload the page.{unmeasured() ? " This scan gives no pixel size, so the outlines have none." : ""}</p>
<ul class="anns" aria-label="Drawn by an agent">
  {#each agentMarks.list as m (m.id)}
    <li><button aria-pressed={m.selected} title={[here(m) ? "" : viewer.page?.series?.series?.[m.series_index], sizeSaid(m)].filter(Boolean).join(": ") || undefined} onclick={() => goToAgentMark(m)}>
      <i class="dot" style:background={m.color}></i><span>{m.name || "Outline"}</span><small>{[sizeOf(m), `${here(m) ? "slice" : "other series, slice"} ${m.slice + 1}`].filter(Boolean).join(" · ")}</small></button></li>
  {/each}
</ul>
<div class="agentdo">
  {#if picked && findings.canAdd}<button class="add" disabled={keeping} onclick={keepIt}><Icon name="plus" size={15} />Keep “{picked.name || "Outline"}” as a finding</button>{/if}
  <button class="add" onclick={() => dialog.showModal()}><Icon name="trash" size={15} />Clear all</button>
</div>
<dialog class="ask" bind:this={dialog} aria-labelledby="ask-clear">
  <h2 id="ask-clear">Clear what the agent drew?</h2>
  <p>{agentMarks.list.length === 1 ? "The outline is" : `All ${agentMarks.list.length} outlines are`} taken off this scan. You can't undo this. To hide them for now, use the eye.</p>
  <div class="line"><button class="cancel" onclick={() => dialog.close()}>Cancel</button><button class="danger" onclick={() => { dialog.close(); removeAgentMarks(agentMarks.list); }}>Clear</button></div>
</dialog>
