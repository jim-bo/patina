<script>
  // A question over the page: a title, what it is about, and its buttons.
  // Esc and Cancel leave everything as it was (rule DLG-1 in docs/design.md).
  // With `action` it is a form whose main button is named for what it does:
  // `onsubmit` resolves to whether it worked, and the dialog then closes.
  let { title, wide = false, action = null, cancel = "Cancel", ready = true, onsubmit, onclose, children } = $props();
  const id = $props.id();
  let dialog;
  let busy = $state(false);
  $effect(() => dialog.showModal());
  export const close = () => dialog?.close();
  async function submit(e) {
    e.preventDefault();
    if (!action || !ready || busy) return;
    busy = true;
    const ok = await onsubmit();
    busy = false;
    if (ok) close();
  }
</script>

{#snippet body()}
  <h2 id="{id}-h">{title}</h2>
  {@render children()}
  <p class="end">
    <button type="button" onclick={close}>{cancel}</button>
    {#if action}<button class="primary" type="submit" disabled={busy || !ready}>{action}</button>{/if}
  </p>
{/snippet}

<dialog bind:this={dialog} class={{ wide }} aria-labelledby="{id}-h" {onclose}>
  {#if onsubmit}<form onsubmit={submit}>{@render body()}</form>{:else}{@render body()}{/if}
</dialog>

<style>
  dialog { width: min(420px, calc(100vw - 32px)); max-height: calc(100dvh - 32px); overflow: auto; background: var(--panel); color: var(--text); border: 1px solid var(--line); border-radius: 12px; padding: 18px; }
  dialog.wide { width: min(620px, calc(100vw - 32px)); }
  dialog::backdrop { background: #0009; }
  h2 { margin: 0 0 14px; font-size: 17px; text-transform: none; letter-spacing: 0; color: var(--text); overflow-wrap: anywhere; }
  dialog :global(p) { margin: 0 0 8px; }
  dialog :global(label) { margin-bottom: 12px; }
  dialog :global(.stack button) { text-align: left; overflow-wrap: anywhere; white-space: normal; min-height: 44px; }
  dialog .end { display: flex; justify-content: flex-end; gap: 8px; margin: 16px 0 0; }
  /* The viewer takes the look off plain buttons, so they get it back here. */
  dialog .end button { padding: 6px 14px; border: 1px solid var(--line); border-radius: 6px; } dialog .end .primary { background: var(--accent-bg); border-color: var(--accent); }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { dialog :global(:is(input:not([type="checkbox"]), textarea, select)) { min-height: 44px; font-size: 16px; } .end button { min-height: 44px; } }
</style>
