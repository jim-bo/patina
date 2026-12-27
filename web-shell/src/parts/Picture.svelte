<script>
  // A scan's or slide's small picture. A scan's comes from its archive,
  // once this is near the screen.
  import { pictureOf } from "../lib/images.svelte.js";
  let { image } = $props();
  let el, src = $state(null), here = $state(false);
  $effect(() => {
    const it = image;
    // Not read back from src: this would then run again, and clear it,
    // each time the picture came.
    src = it.picture ?? null;
    here = false;
    if (it.picture) return;
    const io = new IntersectionObserver((seen) => {
      if (!seen.some((e) => e.isIntersecting)) return;
      io.disconnect();
      pictureOf(it).then((p) => { if (it === image) { src = p; here ||= !p; } });
    }, { rootMargin: "200px" });
    io.observe(el);
    return () => io.disconnect();
  });
</script>
<img bind:this={el} class={{ coming: !here }} src={src ?? undefined} alt="" loading="lazy" draggable="false" onload={() => (here = true)} onerror={() => (here = true)} />

<style>
  .coming { background: var(--raised); animation: coming 1.2s ease-in-out infinite alternate; }
  @keyframes coming { to { background: #40454f; } }
  @media (prefers-reduced-motion: reduce) { .coming { animation: none; } }
</style>
