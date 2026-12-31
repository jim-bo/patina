<script>
  // The places, always there: down the left on a laptop, along the bottom of
  // the pages on a phone, where the viewer has its tasks instead.
  import { untrack } from "svelte";
  import { route } from "../lib/router.svelte.js";
  import { places, loadWork } from "../lib/places.svelte.js";
  import { loadNews } from "../lib/news.svelte.js";
  import { loadCatalog } from "../lib/catalog.svelte.js";
  import { publicSite, saysViewOnly } from "../lib/session.svelte.js";
  import { api } from "../lib/api.js";
  import Icon from "./Icon.svelte";
  import ViewOnly from "./ViewOnly.svelte";

  let docs = $state(null);
  $effect(() => {
    untrack(loadCatalog);
    if (publicSite()) docs = "/docs/";
    else api("/home").then((h) => (docs = h.help?.docs ?? null)).catch(() => {});
  });
  // Work's number and what is new, again whenever the person goes from place
  // to place, and each minute while they look at the page.
  const refresh = () => (loadWork(), loadNews());
  $effect(() => {
    if (route.name) untrack(refresh);
  });
  $effect(() => {
    const t = setInterval(() => document.hidden || refresh(), 60000);
    return () => clearInterval(t);
  });
</script>

<nav class={["rail", { viewing: route.name === "viewer" }]} aria-label="Places">
  {#each places() as p (p.id)}
    {#if p.to}
      <a href={p.to} title={p.about} aria-current={p.now ? "page" : undefined}><Icon name={p.icon} size={22} /><span>{p.name}</span>{#if p.count}<em aria-label="{p.count} open">{p.count}</em>{/if}</a>
    {:else}
      <button disabled title={p.about}><Icon name={p.icon} size={22} /><span>{p.name}</span></button>
    {/if}
  {/each}
  <div class="foot">
    {#if saysViewOnly()}<ViewOnly rail />{/if}
    {#if docs}<a href={docs} target="_blank" rel="noopener" title="How Patina works"><Icon name="help" size={22} /><span>Help</span></a>{/if}
  </div>
</nav>

<style>
  .rail { position: fixed; z-index: 21; inset: 0 auto 0 0; width: var(--rail); display: flex; flex-direction: column; gap: 4px; padding: 8px 4px;
    background: #141517; border-right: 1px solid var(--line); }
  .rail > :is(a, button), .foot > a { position: relative; display: grid; justify-items: center; gap: 3px; width: 100%; padding: 8px 0 6px; border: 0; border-radius: 9px;
    background: none; color: var(--muted); font-size: 12px; line-height: 1.2; text-decoration: none; }
  /* A finger leaves no hover behind, which would look like a second place. */
  @media (hover: hover) { .rail > a:hover, .foot > a:hover { background: var(--raised); color: var(--text); } }
  .rail > a[aria-current] { background: var(--accent-bg); color: #fff; }
  .rail > button:disabled { opacity: 0.45; cursor: default; }
  em { position: absolute; top: 3px; left: calc(50% + 6px); min-width: 17px; padding: 0 4px; border-radius: 9px; background: #6ea8fe; color: #0b1626; font: 650 11px/17px system-ui; text-align: center; }
  .foot { margin-top: auto; display: grid; gap: 4px; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) {
    .rail { inset: auto 0 0; width: auto; height: var(--tabs); flex-direction: row; gap: 2px; padding: 4px 6px calc(4px + env(safe-area-inset-bottom)); border-right: 0; border-top: 1px solid var(--line); }
    .rail > :is(a, button) { flex: 1; min-width: 0; padding: 5px 0; align-content: center; }
    .rail > :is(a, button) { font-size: clamp(10px, 2.9vw, 12px); }
    .foot, .viewing { display: none; }
  }
</style>
