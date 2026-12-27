<script>
  // A person as a round letter, in a colour of their own.
  import { nameOf } from "../lib/sharing.svelte.js";
  let { person, size = 28 } = $props();
  const initials = $derived(nameOf(person).split(/\s+/).filter(Boolean).slice(0, 2).map((w) => w[0]).join("").toUpperCase());
  const hue = $derived([...person.login].reduce((h, c) => (h * 31 + c.codePointAt(0)) % 360, 7));
</script>

<span class="face" style:--hue={hue} style:--size="{size}px" title={nameOf(person)} aria-hidden="true">{initials}</span>

<style>
  .face { width: var(--size); height: var(--size); flex: none; display: inline-grid; place-items: center; border-radius: 50%; background: hsl(var(--hue) 45% 34%); color: #fff;
    font-size: calc(var(--size) * 0.36); font-weight: 650; line-height: 1; border: 2px solid var(--bg); }
</style>
