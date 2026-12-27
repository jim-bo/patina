<script>
  // Over the slide: where the others point, each in the colour of their
  // face, and a frame while following one of them.
  import { followed, people, place, stopFollowing, toScreen } from "../lib/here.svelte.js";
  import { nameOf } from "../lib/sharing.svelte.js";
  const at = $derived(place());
  const hue = (login) => [...login].reduce((h, c) => (h * 31 + c.codePointAt(0)) % 360, 7);
  const marks = $derived(
    at
      ? people()
          .filter((w) => w.pointer)
          .map((w) => ({ w, xy: toScreen(at, w.pointer) }))
          .filter(({ xy: [x, y] }) => x >= at.rect[0] && x <= at.rect[2] && y >= at.rect[1] && y <= at.rect[3])
      : [],
  );
  const whom = $derived(followed());
</script>

<div class="pointers" aria-hidden="true">
  {#each marks as { w, xy } (w.id)}
    <div class="pointer" style:--hue={hue(w.user.login)} style:transform="translate({xy[0]}px, {xy[1]}px)">
      <svg width="16" height="20" viewBox="0 0 16 20"><path d="M1 1v15l4-3.6 2.8 6.1 2.7-1.2-2.7-6H14z" /></svg><span>{nameOf(w.user)}</span>
    </div>
  {/each}
  {#if whom && at}<i class="frame" style:--hue={hue(whom.user.login)} style:left="{at.rect[0]}px" style:top="{at.rect[1]}px" style:width="{at.rect[2] - at.rect[0]}px" style:height="{at.rect[3] - at.rect[1]}px"></i>{/if}
</div>
{#if whom}
  <div class="following" role="status"><span>Following {nameOf(whom.user)}</span><button onclick={stopFollowing}>Stop</button></div>
{/if}

<style>
  .pointers { position: absolute; inset: 0; overflow: hidden; pointer-events: none; }
  .pointer { position: absolute; left: 0; top: 0; }
  .pointer svg { display: block; fill: hsl(var(--hue) 70% 42%); stroke: #fff; stroke-width: 1.5; stroke-linejoin: round; }
  .pointer span { position: absolute; left: 13px; top: 15px; padding: 2px 7px; border-radius: 7px; background: hsl(var(--hue) 45% 34%); color: #fff; font-size: 12px; font-weight: 600; white-space: nowrap; }
  .frame { position: absolute; box-sizing: border-box; border: 3px solid hsl(var(--hue) 60% 50%); }
  .following { position: absolute; z-index: 8; left: 50%; top: 124px; transform: translateX(-50%); display: flex; align-items: center; gap: 10px; padding: 5px 5px 5px 14px; background: #181a1cee; border: 1px solid var(--line); border-radius: 10px; white-space: nowrap; }
  .following button { min-height: 36px; padding: 0 12px; border-radius: 7px; background: var(--raise); }
  @media (max-width: 720px) { .following { top: 70px; } .following button { min-height: 44px; } }
</style>
