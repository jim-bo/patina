<script>
  // Connect one's own Hugging Face account, to see slides whose publisher
  // asks each reader to accept terms.
  import { untrack } from "svelte";
  import { route } from "../lib/router.svelte.js";
  import { hf, loadAccount, connect, disconnect } from "../lib/huggingface.svelte.js";
  import Dialog from "./Dialog.svelte";

  let token = $state("");
  let busy = $state(false);
  let error = $state(null);
  /// What could be seen when it opened; pictures are asked for again if that
  /// changed.
  let before = null;
  const seen = () => JSON.stringify([hf.account?.connected, hf.account?.datasets.map((d) => d.access)]);
  const account = $derived(hf.account);

  async function run(work) {
    busy = true;
    error = null;
    try {
      await work();
      return true;
    } catch (e) {
      error = e.message;
      return false;
    } finally {
      busy = false;
    }
  }
  $effect(() => {
    const p = route.project;
    untrack(() => run(() => loadAccount(p)).then(() => (before = seen())));
  });
  // The dialog stays, to say what the account can read.
  async function submit() {
    if (await run(() => connect(token.trim()))) token = "";
    return false;
  }
  function closed() {
    hf.asked = false;
    if (before !== null && before !== seen()) location.reload();
  }
</script>

<Dialog title="Hugging Face account" cancel="Close" action={account && !account.connected ? "Connect" : null} ready={!!token.trim() && !busy} onsubmit={submit} onclose={closed}>
  <p>Some datasets are given only to people who accept their terms. With your own account connected, you see their slides here. Others in the project need their own.</p>
  {#if account}
    {#each account.datasets as d (d.repo)}
      <div class="set">
        <strong>{d.repo}</strong>
        {#if account.connected}<p class={{ muted: d.access === "granted" }}>{d.message}</p>{/if}
        {#if d.access !== "granted"}<a href={d.page} target="_blank" rel="noopener">Read and accept the terms</a>{/if}
      </div>
    {/each}
    {#if account.connected}
      <p role="status">{account.name ? `Connected as ${account.name}.` : "Connected, but Hugging Face did not say whose account it is."}</p>
      <p class="does">
        {#if account.datasets.some((d) => d.access !== "granted")}<button type="button" disabled={busy} onclick={() => run(() => loadAccount(route.project, true))}>Check again</button>{/if}
        <button type="button" disabled={busy} onclick={() => run(disconnect)}>Disconnect</button>
      </p>
    {:else}
      <p><a href={account.token_page} target="_blank" rel="noopener">Create a token</a>, then paste it here.</p>
      <label>Access token <input type="password" autocomplete="off" spellcheck="false" bind:value={token} disabled={busy} /></label>
      <p class="muted small">The server keeps it encrypted and uses it for you alone. Whoever runs the server could read it, so use a token that can only read.</p>
    {/if}
  {:else if busy}
    <p class="muted" role="status">Asking Hugging Face…</p>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</Dialog>

<style>
  .set { border: 1px solid var(--line); border-radius: 8px; padding: 10px 12px; margin: 0 0 12px; overflow-wrap: anywhere; }
  .set p { margin: 4px 0; }
  .does { display: flex; flex-wrap: wrap; gap: 8px; }
  input { width: 100%; }
</style>
