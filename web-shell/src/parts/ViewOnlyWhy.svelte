<script>
  // What view-only means here, and where a person can do more.
  import { session, signInUrl } from "../lib/session.svelte.js";
</script>

<div>
  {#if session.me}
    <p>This is one of the site's examples: you can look at everything, but not change it. To draw on a slide, add it to a project of your own.</p>
  {:else if signInUrl()}
    <p>You can look at everything here, but not change it. Sign in to make your own projects, draw on slides and export your annotations.</p>
    <a href={signInUrl()}>Sign in</a>
  {:else}
    <p>You can look at everything here, but not change it. To draw, find cells or open your own slides, use the Patina app.</p>
    <a href="https://github.com/jim-bo/patina/releases" target="_blank" rel="noopener">Get the app</a>
  {/if}
</div>

<style>
  p { margin: 10px 0; font-size: 14px; line-height: 1.45; color: var(--text); white-space: normal; }
  a { display: inline-flex; align-items: center; min-height: 40px; padding: 0 14px; border-radius: 8px; background: #2d5a9e; color: #fff; font-weight: 600; text-decoration: none; }
  a:hover { background: #3566b0; }
</style>
