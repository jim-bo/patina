<script>
  import { MARKS } from "./data.js";
  let { state, size = 14 } = $props();
  const m = $derived(MARKS[state]);
</script>

<svg width={size} height={size} viewBox="0 0 14 14" aria-hidden="true">{#if m.line}<path d="M3 7h8" stroke={m.colour} stroke-width="1.6" />{:else}<circle cx="7" cy="7" r="5.6" fill="none" stroke={m.colour} stroke-width="1.6" stroke-dasharray={m.dash} />{#if m.fill}<path d={m.fill} fill={m.colour} />{/if}{/if}</svg>
