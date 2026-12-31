<script>
  // Patients who share a name: each is counted, though they may be one
  // person. The words are those of namesakes_said in the core.
  import { studySaid } from "../lib/patients.svelte.js";
  let { all = [] } = $props();
  const names = $derived(all.slice(0, 3).map((n) => n.id).join(", ") + (all.length > 3 ? ` and ${all.length - 3} more` : ""));
</script>

{#if all.length}
  <p class="note" role="note">
    {#if all.length === 1}{all[0].studies.length} patients here are named {all[0].id}: {all[0].studies.map((s) => `one from ${studySaid(s)}`).join(", ")}. They may be the same person.
    {:else}{all.length} names here are each used by more than one patient, from different studies: {names}. They may be the same people.{/if}
    Patina can't tell, so it counts each as a patient. The images of one name are together where images are listed by patient.
  </p>
{/if}

<style>
  .note { border-left: 3px solid #e9b35a; padding: 2px 0 2px 12px; margin: 0 0 14px; max-width: 80ch; overflow-wrap: anywhere; }
</style>
