<script>
  // A table that scrolls sideways where it is wider than its place, and then
  // says which columns are out of sight.
  let { label, children } = $props();
  let box = $state();
  let hidden = $state(null); // { side, names }
  function look() {
    if (!box?.clientWidth || box.scrollWidth <= box.clientWidth + 1) return (hidden = null);
    const { left, right } = box.getBoundingClientRect();
    const heads = [...box.querySelectorAll("thead th")].map((th) => [th.innerText, th.getBoundingClientRect()]);
    const past = (side, out) => ({ side, names: heads.filter(([, r]) => out(r)).map(([name]) => name) });
    const on = past("right", (r) => r.right > right + 2);
    hidden = on.names.length ? on : past("left", (r) => r.left < left - 2);
  }
  $effect(() => {
    const seen = new ResizeObserver(look);
    seen.observe(box);
    seen.observe(box.firstElementChild);
    return () => seen.disconnect();
  });
  const list = (names) => (names.length > 4 ? `${names.slice(0, 3).join(", ")} and ${names.length - 3} more` : names.join(", "));
</script>

{#if hidden}<p class="more">More to the {hidden.side}: {list(hidden.names)}</p>{/if}
<div class={["across", hidden?.side]}>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="rows" tabindex="0" role="region" aria-label={label} bind:this={box} onscroll={look}>{@render children()}</div>
</div>

<style>
  .more { margin: 12px 0 6px; color: var(--muted); font-size: 13px; }
  .across { position: relative; margin: 12px 0; } .more + .across { margin-top: 0; }
  .across::before, .across::after { content: ""; position: absolute; z-index: 1; top: 1px; bottom: 1px; width: 32px; pointer-events: none; opacity: 0; }
  .across::before { left: 1px; background: linear-gradient(90deg, var(--bg), transparent); border-radius: 8px 0 0 8px; } .across::after { right: 1px; background: linear-gradient(270deg, var(--bg), transparent); border-radius: 0 8px 8px 0; }
  .across.left::before, .across.right::after { opacity: 1; }
  .rows { overflow: auto; max-height: 60vh; border: 1px solid var(--line); border-radius: 8px; } .rows :global(table) { width: max-content; min-width: 100%; }
  .rows :global(:is(th, td)) { width: auto; max-width: 280px; padding: 6px 12px; } .rows :global(th) { position: sticky; top: 0; background: var(--panel); border-top: 0; }
</style>
