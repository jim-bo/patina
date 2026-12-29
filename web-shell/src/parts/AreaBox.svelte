<script>
  // Over the slide: a frame round the area that a person is asked to judge.
  import { place, toScreen } from "../lib/here.svelte.js";
  import { route } from "../lib/router.svelte.js";
  import { judging } from "../lib/multiplexqc.svelte.js";
  const at = $derived(place());
  const a = $derived(judging.area?.slide === route.slide ? judging.area : null);
  const xy = $derived(at && a && toScreen(at, [a.x, a.y]));
</script>

{#if xy}
  <div class="over" aria-hidden="true" style:left="{at.rect[0]}px" style:top="{at.rect[1]}px" style:width="{at.rect[2] - at.rect[0]}px" style:height="{at.rect[3] - at.rect[1]}px">
    <i style:width="{a.side * at.zoom}px" style:height="{a.side * at.zoom}px" style:transform="translate({xy[0] - at.rect[0]}px, {xy[1] - at.rect[1]}px)"></i>
  </div>
{/if}

<style>
  .over { position: absolute; overflow: hidden; pointer-events: none; }
  i { position: absolute; left: 0; top: 0; box-sizing: border-box; border: 2px solid #fff; outline: 1px solid #000; }
</style>
