<script>
  // Find someone by name, or a group, and pick one: under the words typed,
  // up to eight that fit.
  import { findPeople, nameOf } from "../lib/sharing.svelte.js";
  import Face from "./Face.svelte";
  import Icon from "./Icon.svelte";
  /// `onpick` gets { user } or { group }. `without`: the logins that are in
  /// already.
  let { label, what, without = [], none, onpick } = $props();
  const id = $props.id();
  let q = $state("");
  let found = $state(null);
  let error = $state(null);
  $effect(() => {
    const words = q.trim();
    found = error = null;
    if (!words) return;
    let old = false;
    const t = setTimeout(() => findPeople(words, what).then((f) => old || (found = f)).catch((e) => old || (error = e.message)), 200);
    return () => ((old = true), clearTimeout(t));
  });
  const people = $derived((found?.people ?? []).filter((p) => !without.includes(p.login)));
  const inAlready = $derived((found?.people ?? []).length - people.length);
  function pick(what) {
    q = "";
    onpick(what);
  }
  // Enter picks the first, and never sends a form around this.
  function key(e) {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (people[0]) pick({ user: people[0] });
    else if (found?.groups[0]) pick({ group: found.groups[0] });
  }
</script>

<label for="{id}-q">{label}</label>
<input id="{id}-q" class="wide" autocomplete="off" spellcheck="false" placeholder="Type a name" maxlength="100" bind:value={q} onkeydown={key} />
{#if q.trim()}
  <div class="found" aria-live="polite">
    {#if error}<p class="error" role="alert">{error}</p>
    {:else if !found}<p class="muted">Looking…</p>
    {:else}
      {#each people as p (p.login)}<button type="button" onclick={() => pick({ user: p })}><Face person={p} /><span class="grow">{nameOf(p)}{" "}{#if nameOf(p) !== p.login}<small class="muted">{p.login}</small>{/if}</span></button>{/each}
      {#each found.groups as g (g)}<button type="button" onclick={() => pick({ group: g })}><span class="many"><Icon name="people" size={18} /></span><span class="grow">{g}{" "}<small class="muted">everyone in this group</small></span></button>{/each}
      {#if !people.length && !found.groups.length}<p class="muted">{inAlready ? "They are here already." : none}</p>{/if}
    {/if}
  </div>
{/if}

<style>
  label { margin-bottom: 4px; }
  .found { border: 1px solid var(--line); border-radius: 8px; margin-top: 4px; padding: 4px; background: var(--raised); }
  .found p { margin: 6px 8px; }
  .found button { display: flex; align-items: center; gap: 10px; width: 100%; min-height: 44px; border: 0; background: none; text-align: left; white-space: normal; }
  .found button:hover { background: #393e46; }
  .many { width: 28px; display: grid; place-items: center; color: var(--muted); }
</style>
