<script>
  // Faces of who else has this slide open, and a menu to follow one of them
  // and to say whether others see where I look.
  import { follow, here, people, setShown, stopFollowing } from "../lib/here.svelte.js";
  import { nameOf } from "../lib/sharing.svelte.js";
  import Face from "./Face.svelte";
  let { most = 3 } = $props();
  let open = $state(false);
  let box;
  const all = $derived(people());
  const count = $derived(all.length + here.agents.length);
  const names = $derived(new Intl.ListFormat("en").format([...all.map((w) => nameOf(w.user)), ...here.agents.map((a) => `${a.agent} (AI)`)]));
  const doing = (w) => {
    if (w.following && w.following === here.you) return "Follows you";
    const whom = w.following && here.windows.find((x) => x.id === w.following);
    if (whom) return `Follows ${nameOf(whom.user)}`;
    return w.view ? "" : "View not shown";
  };
</script>

<svelte:window onclick={(e) => open && !box?.contains(e.target) && (open = false)} onkeydown={(e) => e.key === "Escape" && open && ((open = false), e.stopPropagation())} />

{#if count}
  <div class="here" bind:this={box}>
    <button class="faces" aria-haspopup="true" aria-expanded={open} aria-label="Also here: {names}" title="Also here: {names}" onclick={() => (open = !open)}>
      {#each all.slice(0, most) as w (w.id)}<Face person={w.user} />{/each}
      {#if here.agents.length && all.length < most}<span class="ai badge" aria-hidden="true">AI</span>{/if}
      {#if count > most}<span class="more">+{count - most}</span>{/if}
    </button>
    {#if open}
      <section class="who" aria-label="On this slide now">
        <h3>On this slide now</h3>
        <ul>
          {#each all as w (w.id)}
            <li>
              <Face person={w.user} /><span class="name">{nameOf(w.user)}{#if doing(w)}<small>{doing(w)}</small>{/if}</span>
              {#if w.id === here.following}<button class="do" onclick={stopFollowing}>Stop</button>
              {:else if w.view}<button class="do" aria-label="Follow {nameOf(w.user)}" onclick={() => { follow(w); open = false; }}>Follow</button>{/if}
            </li>
          {/each}
          {#each here.agents as a (a.id)}
            <li><span class="ai badge" aria-hidden="true">AI</span><span class="name">{a.agent}<small>AI, adding notes</small></span></li>
          {/each}
        </ul>
        {#if all.length}<label><input type="checkbox" checked={here.shown} onchange={(e) => setShown(e.currentTarget.checked)} /><span>Let them see where I look and point</span></label>{/if}
      </section>
    {/if}
  </div>
{/if}

<style>
  .here { position: relative; }
  .here .faces { display: flex; align-items: center; height: 46px; padding: 0 8px; }
  .faces :global(.face + .face) { margin-left: -9px; }
  .badge { display: inline-grid; place-items: center; width: 28px; height: 28px; flex: none; border-radius: 50%; font-size: 11px; font-weight: 700; background: var(--acc-bg); color: var(--text); }
  .more { margin-left: 5px; color: var(--soft); font-size: 13px; }
  .who { position: absolute; z-index: 20; top: calc(100% + 6px); right: 0; width: 290px; max-width: calc(100vw - 24px); padding: 12px; background: var(--raise); border: 1px solid var(--line); border-radius: 10px; box-shadow: 0 10px 30px #0009; }
  h3 { margin: 0 0 6px; font-size: 14px; }
  ul { list-style: none; margin: 0; padding: 0; }
  li { display: flex; align-items: center; gap: 10px; min-height: 44px; }
  label input { flex: none; width: auto; }
  .name { flex: 1; font-weight: 400; min-width: 0; overflow-wrap: anywhere; }
  .name small { display: block; }
  .here .do { height: 36px; padding: 0 12px; border: 1px solid var(--line); border-radius: 8px; }
  label { display: flex; flex-direction: row; align-items: center; gap: 9px; min-height: 44px; margin-top: 6px; padding-top: 6px; border-top: 1px solid var(--line); font-size: 14px; }
</style>
