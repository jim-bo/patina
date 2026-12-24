<script>
  // An agent wants to open a slide or go to another place while Follow is
  // off. The viewer holds its call until this card is answered.
  import { run, viewer } from "../lib/viewer.svelte.js";

  const ask = $derived(viewer.page?.ask);
  let error = $state("");
  const answer = (a) => {
    error = "";
    run("notes.let-move", { answer: a, ask: ask.id }).catch((e) => (error = String(e.message || e)));
  };
</script>

{#if ask}
  <section class="agent-ask" role="alert" aria-label="An agent asks">
    <p><span class="ai">AI</span> <strong>{ask.agent}</strong> wants to {ask.what}</p>
    {#if error}<p class="error">{error}</p>{/if}
    <div>
      <button onclick={() => answer("go")} title="Let it do this once">Go there</button>
      <button onclick={() => answer("follow")} title="Let it move your screen from now on. Follow in the Notes panel turns this off.">Keep following</button>
      <button onclick={() => answer("stay")} title="Nothing moves, and it is told so">Stay here</button>
    </div>
  </section>
{/if}

<style>
  .agent-ask { position: fixed; z-index: 60; top: 76px; left: 50%; transform: translateX(-50%); width: max-content; max-width: min(440px, calc(100vw - 24px)); padding: 12px 14px; border-radius: 12px; border: 1px solid #b892ff; background: #181a1c; color: #eef0f1; box-shadow: 0 8px 26px #0008; }
  p { margin: 0 0 10px; overflow-wrap: anywhere; }
  .ai { padding: 1px 6px; border-radius: 6px; background: #b892ff; color: #15191d; font-size: 12px; font-weight: 700; }
  .error { color: #ffb4ab; }
  div { display: flex; flex-wrap: wrap; gap: 8px; }
  button { min-height: 40px; padding: 8px 12px; border: 0; border-radius: 8px; background: #2c3034; color: inherit; font: inherit; font-weight: 600; cursor: pointer; }
  button:hover { background: #3a3f44; }
  /* Under the bars, clear of the drawing tools. */
  @media (min-width: 700px) { .agent-ask { top: 126px; } }
</style>
