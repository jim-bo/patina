<script>
  // The server's terms of use, asked once per version before anything else.
  import { api } from "../lib/api.js";
  import { session, acceptTerms, signOut } from "../lib/session.svelte.js";

  let terms = $state(null);
  let error = $state(null);
  let busy = $state(false);

  $effect(() => {
    api("/terms")
      .then((t) => (terms = t))
      .catch((e) => (error = e.message));
  });

  async function accept() {
    busy = true;
    error = null;
    try {
      await acceptTerms(terms.version);
    } catch (e) {
      // 409: the terms changed while they read; show the new ones.
      error = e.message;
      if (e.status === 409) terms = await api("/terms").catch(() => terms);
    } finally {
      busy = false;
    }
  }
</script>

<main class="page narrow">
  <h1>{terms?.title ?? session.me?.terms?.title ?? "Terms of use"}</h1>
  <p class="muted">Please read and accept these terms to use {session.server?.name ?? "this server"}.</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if terms}
    <!-- The server renders its own Markdown (theme folder, set by its administrator). -->
    <article class="terms">{@html terms.html}</article>
    <div class="row">
      <button class="primary" disabled={busy} onclick={accept}>I accept</button>
      <button class="ghost" onclick={signOut}>Sign out</button>
    </div>
    <p class="muted small">Version {terms.version}</p>
  {:else if !error}
    <p class="muted" role="status">Loading the terms…</p>
  {/if}
</main>
