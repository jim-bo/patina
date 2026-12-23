<script>
  // A scan's or slide's small picture. A scan's comes from its archive,
  // once this is near the screen.
  import { pictureOf } from "../lib/images.svelte.js";
  let { image } = $props();
  let el, src = $state(null);
  $effect(() => {
    const it = image;
    // Not read back from src: this would then run again, and clear it,
    // each time the picture came.
    src = it.picture ?? null;
    if (it.picture) return;
    const io = new IntersectionObserver((seen) => {
      if (!seen.some((e) => e.isIntersecting)) return;
      io.disconnect();
      pictureOf(it).then((p) => { if (it === image) src = p; });
    }, { rootMargin: "200px" });
    io.observe(el);
    return () => io.disconnect();
  });
</script>
<img bind:this={el} src={src ?? undefined} alt="" loading="lazy" draggable="false" />
