<script>
  // On a page that isn't there: ask for the project the link leads to. The
  // words, like the server's answer, are the same whether or not it exists.
  import { askAccess, mayAsk } from "../lib/sharing.svelte.js";
  let { project } = $props();
  let stage = $state("ask");
  let error = $state(null);
  $effect(() => {
    project;
    stage = "ask";
    error = null;
  });
  async function ask() {
    stage = "asking";
    error = null;
    try {
      await askAccess(project);
      stage = "asked";
    } catch (e) {
      stage = "ask";
      error = e.message;
    }
  }
</script>

{#if mayAsk()}
  {#if stage === "asked"}<p role="status">Asked. If there is a project here, its owner now sees that you would like to open it. Once they share it, this link works and the project is on your Home page.</p>
  {:else}<button class="primary" disabled={stage === "asking"} onclick={ask}>Ask for access</button>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
{/if}
