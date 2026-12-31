<script>
  import { MARKS } from "./data.js";
  let { state, size = 14 } = $props();
  const m = $derived(MARKS[state]);
</script>

<svg width={size} height={size} viewBox="0 0 14 14" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.6">{#if m.sign}<path d={m.sign} />{:else}<circle cx="7" cy="7" r="5.6" />{#if m.fill}<path d={m.fill} fill="currentColor" stroke="none" />{/if}{/if}</svg>
