<script>
  // "View only": the label of a public site's pages, and why (rule PAR-2 in
  // docs/design.md). In the rail on a laptop, in the header on a phone.
  import Icon from "./Icon.svelte";
  import ViewOnlyWhy from "./ViewOnlyWhy.svelte";
  let { rail = false } = $props();
  let open = $state(false);
  let root;
</script>

<svelte:window
  onclick={(e) => !root?.contains(e.target) && (open = false)}
  onkeydowncapture={(e) => {
    if (!open || e.key !== "Escape") return;
    e.stopPropagation();
    open = false;
  }}
/>
<div class={["viewonly", { rail }]} bind:this={root}>
  <button aria-expanded={open} title="What this means" onclick={() => (open = !open)}><Icon name="eye" size={rail ? 22 : 16} /><span>View only</span></button>
  {#if open}<div class="why"><ViewOnlyWhy /></div>{/if}
</div>

<style>
  .viewonly { position: relative; }
  button { display: flex; align-items: center; gap: 6px; padding: 4px 10px; border-radius: 16px; background: #2f2a1c; border: 1px solid #6d5c2c; color: #f0d68a; font-size: 13px; white-space: nowrap; }
  button:hover { background: #3a3421; }
  .rail button { width: 100%; flex-direction: column; gap: 3px; padding: 7px 0 6px; border-radius: 9px; font-size: 12px; line-height: 1.2; }
  .why { position: absolute; z-index: 30; right: 0; top: calc(100% + 8px); width: min(300px, calc(100vw - 24px)); padding: 4px 14px 14px; background: var(--raised); border: 1px solid var(--line); border-radius: 12px; box-shadow: 0 10px 30px #000a; }
  .rail .why { right: auto; top: auto; left: calc(100% + 10px); bottom: 0; }
  @media (max-width: 720px), (max-width: 960px) and (max-height: 500px) { button { min-height: 36px; } }
</style>
