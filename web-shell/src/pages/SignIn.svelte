<script>
  // Sign in: the server's providers first (as its own sign-in page orders
  // them), then a password, then "Try it as a guest" where the server
  // allows guests. Stays on this page, so the viewer download carries on.
  import { session, signIn, signInAsGuest, providerUrl } from "../lib/session.svelte.js";

  let login = $state("");
  let password = $state("");
  let busy = $state(false);
  let error = $state(null);

  const info = $derived(session.server);
  const methods = $derived(info?.sign_in ?? ["password"]);
  const providers = $derived(info?.providers ?? []);

  async function attempt(f) {
    busy = true;
    error = null;
    try {
      await f();
    } catch (e) {
      error = e.message || String(e);
    } finally {
      busy = false;
    }
  }
  const submit = (e) => {
    e.preventDefault();
    attempt(() => signIn(login.trim(), password));
  };
</script>

<main class="page narrow">
  <h1>Sign in{info?.name ? ` to ${info.name}` : ""}</h1>

  {#if info?.single_user}
    <p>This Patina runs on one computer for one person. Open it with the link that
      <code>patina serve</code> prints, or run <code>patina serve</code> again for a new link.</p>
  {:else}
    {#if error || session.error}<p class="error" role="alert">{error || session.error}</p>{/if}

    {#if providers.length}
      <ul class="stack" aria-label="Sign in with">
        {#each providers as p (p.id)}
          <li><a class="button primary wide" href={providerUrl(p.id)}>Sign in with {p.label}</a></li>
        {/each}
      </ul>
    {/if}

    {#if methods.includes("password")}
      {#if providers.length}<p class="or muted"><span>or</span></p>{/if}
      <form class="stack" onsubmit={submit}>
        <label>Login
          <input name="login" autocomplete="username" required bind:value={login} />
        </label>
        <label>Password
          <input name="password" type="password" autocomplete="current-password" required bind:value={password} />
        </label>
        <button class="primary wide" type="submit" disabled={busy}>{busy ? "Signing in…" : "Sign in"}</button>
      </form>
    {/if}

    {#if methods.includes("guest")}
      <p class="or muted"><span>or</span></p>
      <button class="wide" disabled={busy} onclick={() => attempt(signInAsGuest)}>Try it as a guest</button>
      <p class="muted small">A guest account needs no password. It and its projects are removed after you sign out
        or stop using it.</p>
    {/if}

    {#if !methods.length}
      <p class="muted">This server has no way to sign in from the browser. Ask its administrator.</p>
    {/if}
  {/if}
</main>
