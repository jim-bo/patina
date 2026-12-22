<script>
  // A scan's or slide's small picture. A scan's comes from its archive,
  // once this is near the screen.
  import { pictureOf } from "../lib/images.svelte.js";
  let { image } = $props();
  let el, src = $state(null);
  $effect(() => {
    const it = image;
    src = it.picture;
    if (src) return;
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
